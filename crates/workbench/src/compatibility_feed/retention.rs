//! The signature covers the release. Only scheduling and the per-revision
//! expiry latch are local. Never infer a veto or a pack digest from metadata.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClockSample {
    local: i64,
    https: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Floor {
    veto_floor: u32,
    envelope: Envelope,
    expired_latch: Option<u32>,
    clock: Option<ClockSample>,
}

impl Floor {
    fn expired(&self, release: &Release, now: i64) -> bool {
        if self.expired_latch == Some(self.veto_floor) {
            return true;
        }
        let effective = self.clock.as_ref().map_or(now, |sample| {
            // Preserve elapsed local time on a slow clock. A fast clock
            // corrected backwards (even partially) starts using the wall
            // clock again, never an instant before the accepted sample.
            let elapsed = now.saturating_sub(sample.local);
            if sample.local > sample.https && now < sample.local {
                now.max(sample.https)
            } else {
                sample.https.saturating_add(elapsed.max(0))
            }
        });
        release.expires_at.timestamp() <= effective
    }
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) active: Option<(Cache, Release)>,
    current: Option<(Floor, Release)>,
}

fn conflict() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::IntegrityMismatch,
        "兼容规则版本回退或同版本内容变更，已拒绝更新。",
    )
}

impl Source {
    pub(super) fn snapshot(
        &self,
        dir: &Path,
        flavor: &str,
        repair: bool,
    ) -> Result<Snapshot, WorkbenchError> {
        let active = match self.cached(dir, flavor) {
            Ok(value) => value,
            Err(error)
                if repair
                    && matches!(
                        error.code,
                        ErrorCode::SignatureFailed | ErrorCode::PreconditionFailed
                    ) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        let mut current =
            if let Some(bytes) = read_file(&dir.join("veto_floor.json"), MAX_BYTES + 2048)? {
                let floor: Floor = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                let release = self.verify(&floor.envelope, flavor)?;
                if floor.veto_floor != release.revision
                    || floor.expired_latch.is_some_and(|r| r != floor.veto_floor)
                {
                    return Err(invalid());
                }
                Some((floor, release))
            } else {
                None
            };
        // Legacy active.json also establishes a floor. Read it without
        // migration during previews and scan-only compatibility checks.
        if let Some((cache, release)) = &active {
            if let Some((floor, _)) = &current {
                if floor.veto_floor == release.revision
                    && floor.envelope.payload != cache.envelope.payload
                {
                    return Err(conflict());
                }
            }
            if current
                .as_ref()
                .is_none_or(|(f, _)| f.veto_floor < release.revision)
            {
                current = Some((
                    Floor {
                        veto_floor: release.revision,
                        envelope: cache.envelope.clone(),
                        expired_latch: None,
                        clock: None,
                    },
                    release.clone(),
                ));
            }
        }
        Ok(Snapshot { active, current })
    }
}

impl Snapshot {
    pub(super) fn view(&self, now: i64) -> CompatibilityFeed {
        let Some((floor, release)) = self.current.as_ref() else {
            return CompatibilityFeed::empty();
        };
        let published = self.active.as_ref().map(|(_, r)| r);
        let pending = published.is_none_or(|r| r.revision != floor.veto_floor);
        let expired = floor.expired(release, now);
        if !expired && !pending {
            return release.clone().active();
        }
        let mut result = CompatibilityFeed {
            configured: true,
            revision: published.map_or(0, |r| r.revision),
            veto_floor: floor.veto_floor,
            expires_at: Some(release.expires_at.to_rfc3339()),
            expired,
            pending_assets: pending,
            manifest_sha256: published.and_then(|r| r.manifest_sha256.clone()),
            ..Default::default()
        };
        result.vetoes = release
            .rules
            .iter()
            // The last published packs are still selectable until their
            // replacement is verified and activated. Keep their vetoes too.
            .chain(
                published
                    .filter(|_| pending)
                    .into_iter()
                    .flat_map(|r| &r.rules),
            )
            .filter(|r| !r.plugin || !r.localization || r.minimum_manager_version.is_some())
            .cloned()
            .map(|mut rule| {
                rule.verified = false;
                rule.plugin_revision = None;
                rule
            })
            .collect();
        result.warning = Some(
            if expired {
                "兼容规则已过期，保留禁用规则与已验证词库，已暂停自动恢复。"
            } else {
                "兼容规则已更新，词库尚未同步完成。禁用规则已生效，将重试下载。"
            }
            .into(),
        );
        result
    }

    pub(super) fn latch(&mut self, dir: &Path, tx: &str, now: i64) -> Result<(), WorkbenchError> {
        if let Some((floor, release)) = &mut self.current {
            if floor.expired_latch.is_none() && floor.expired(release, now) {
                floor.expired_latch = Some(floor.veto_floor);
                write_atomic_json(&checked_path(&dir.join("veto_floor.json"))?, floor, tx)?;
            }
        }
        Ok(())
    }

    pub(super) fn pending(&self, now: i64) -> Option<(Envelope, Release)> {
        let (floor, release) = self.current.as_ref()?;
        if floor.expired(release, now)
            || self
                .active
                .as_ref()
                .is_some_and(|(_, r)| r.revision >= release.revision)
        {
            return None;
        }
        Some((floor.envelope.clone(), release.clone()))
    }

    pub(super) fn accept(
        &mut self,
        dir: &Path,
        tx: &str,
        envelope: Envelope,
        release: Release,
        now: i64,
        date: Option<&str>,
    ) -> Result<(), WorkbenchError> {
        let same = if let Some((previous, _)) = &self.current {
            if release.revision < previous.veto_floor
                || (release.revision == previous.veto_floor
                    && envelope.payload != previous.envelope.payload)
            {
                return Err(conflict());
            }
            (release.revision == previous.veto_floor).then_some(previous)
        } else {
            None
        };
        // Date is transport metadata. A same-revision response can neither
        // reset the original sample nor latch a fresh revision as expired.
        // For a new revision, a backwards correction needs corroboration by
        // an earlier accepted observation. Do not carry a future wall-clock
        // observation beyond the lifetime of the signed release that saw it.
        let clock = if let Some(previous) = same {
            previous.clock.clone()
        } else {
            let observed = self
                .current
                .as_ref()
                .and_then(|(floor, _)| floor.clock.as_ref().map(|sample| sample.https))
                .or_else(|| {
                    self.active.as_ref().and_then(|(cache, active)| {
                        (cache.checked_at < active.expires_at.timestamp())
                            .then_some(cache.checked_at)
                    })
                });
            date.and_then(|value| DateTime::parse_from_rfc2822(value).ok())
                .map(|date| date.timestamp())
                .filter(|https| {
                    *https >= now
                        || (now >= release.expires_at.timestamp()
                            && observed.is_some_and(|prior| prior <= *https))
                })
                .map(|https| ClockSample { local: now, https })
        };
        let floor = Floor {
            veto_floor: release.revision,
            envelope,
            clock,
            expired_latch: same.and_then(|previous| previous.expired_latch),
        };
        if floor.expired(&release, now) {
            if same.is_some() {
                self.current = Some((floor, release));
                self.latch(dir, tx, now)?;
            }
            return Err(WorkbenchError::precondition(
                "收到的兼容规则已过期，已拒绝更新。",
            ));
        }
        // This publication is separate from active.json by design. A crash
        // or asset failure leaves the signed restrictions in force.
        write_atomic_json(&checked_path(&dir.join("veto_floor.json"))?, &floor, tx)?;
        self.current = Some((floor, release));
        Ok(())
    }
}
