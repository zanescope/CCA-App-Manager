//! Native policy and single-use confirmation for the Codex account sidebar.

use ring::rand::{generate, SystemRandom};
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use workbench::{
    AccountSidebarAssets, AccountSidebarBalanceCurrency, AccountSidebarBalanceFormat,
    AccountSidebarNewApiBalanceScope, AccountSidebarPolicy, CodexAccountSidebarAction,
    WorkbenchError,
};

use crate::{
    connections::ConnectionIpcState,
    flavor::{
        CodexBalanceCurrency, CodexBalanceResponseFormat, CodexNewApiBalanceScope,
        PortalPresentation,
    },
    portal::{account_website, plugin_web_actions, PortalClient},
};

pub(crate) fn installation_assets(
    _addon: Option<&'static [u8]>,
) -> Option<AccountSidebarAssets<'static>> {
    #[cfg(all(windows, cca_codex_account_sidebar))]
    {
        Some(AccountSidebarAssets {
            main: workbench::CODEX_ACCOUNT_PORTAL_MAIN_CJS,
            preload: include_bytes!("../../crates/adapters/codex/src/account_portal/preload.js"),
            #[cfg(cca_codex_route_switch)]
            route_switch: Some((
                include_bytes!("../../crates/adapters/codex/src/account_portal/route-switch.cjs"),
                _addon?,
            )),
            #[cfg(not(cca_codex_route_switch))]
            route_switch: None,
        })
    }
    #[cfg(not(all(windows, cca_codex_account_sidebar)))]
    {
        None
    }
}

pub(crate) fn installation_policy(
    connections: &ConnectionIpcState,
    action: CodexAccountSidebarAction,
    addon: Option<&'static [u8]>,
) -> Result<Option<AccountSidebarPolicy>, WorkbenchError> {
    if action == CodexAccountSidebarAction::Remove {
        return Ok(None);
    }
    let flavor = &connections.flavor;
    let Some(assets) = installation_assets(addon) else {
        return Ok(None);
    };
    if flavor
        .flavor_id
        .eq_ignore_ascii_case(workbench::default_flavor_id())
    {
        return Ok(None);
    }
    let Some(portal) = flavor.client_portal.as_ref().filter(|portal| {
        portal.codex_in_process_sidebar
            && portal.clients.codex
            && portal.presentations.codex == Some(PortalPresentation::Sidebar)
    }) else {
        return Ok(None);
    };
    let policy = &connections.account.policy;
    let validation = policy
        .validation
        .as_ref()
        .ok_or_else(|| WorkbenchError::precondition("此发行版缺少 Codex 密钥核验策略。"))?;
    let endpoints = flavor.endpoint_policy();
    endpoints.validated_endpoint(&validation.url)?;
    let sidebar = if let Some(balance) = &policy.codex_in_process_balance {
        let approved = url::Url::parse(&balance.endpoint.url).is_ok_and(|target| {
            target
                .host_str()
                .is_some_and(|host| portal.allowed_portal_hosts.iter().any(|name| name == host))
        });
        if !approved {
            return Err(WorkbenchError::precondition(
                "此发行版未授权 Codex 余额端点。",
            ));
        }
        let format = match balance.format {
            CodexBalanceResponseFormat::ReportedBalance => {
                AccountSidebarBalanceFormat::ReportedBalance
            }
            CodexBalanceResponseFormat::CnyUsage => AccountSidebarBalanceFormat::CnyUsage,
            CodexBalanceResponseFormat::UsdKeyBudget => AccountSidebarBalanceFormat::UsdKeyBudget,
            CodexBalanceResponseFormat::UsdKeyLimit => AccountSidebarBalanceFormat::UsdKeyLimit,
            CodexBalanceResponseFormat::Sub2ApiUsage => AccountSidebarBalanceFormat::Sub2ApiUsage,
            CodexBalanceResponseFormat::NewApiTokenUsage {
                scope,
                currency,
                quota_units_per_currency_unit,
            } => AccountSidebarBalanceFormat::NewApiTokenUsage {
                scope: match scope {
                    CodexNewApiBalanceScope::KeyBudget => {
                        AccountSidebarNewApiBalanceScope::KeyBudget
                    }
                    CodexNewApiBalanceScope::Wallet => AccountSidebarNewApiBalanceScope::Wallet,
                },
                currency: match currency {
                    CodexBalanceCurrency::Cny => AccountSidebarBalanceCurrency::Cny,
                    CodexBalanceCurrency::Usd => AccountSidebarBalanceCurrency::Usd,
                },
                quota_units_per_currency_unit,
            },
        };
        AccountSidebarPolicy::configured_balance(
            &balance.endpoint.url,
            &validation.url,
            balance.endpoint.cooldown_secs,
            validation.cooldown_secs,
            format,
            balance.allow_model_key_on_balance_origin,
        )?
    } else if let Some(balance) = &policy.balance {
        AccountSidebarPolicy::configured(
            &balance.endpoint.url,
            &validation.url,
            balance.endpoint.cooldown_secs,
            validation.cooldown_secs,
        )?
    } else {
        AccountSidebarPolicy::validation_only(&validation.url, validation.cooldown_secs)?
    };
    let web_actions = plugin_web_actions(flavor, PortalClient::Codex)
        .chain(
            policy
                .homepage
                .iter()
                .map(|home| ("homepage", home.label.as_str(), home.url.as_str())),
        )
        .collect::<Vec<_>>();
    for (_, _, url) in &web_actions {
        account_website(flavor, PortalClient::Codex, url)
            .map_err(|_| WorkbenchError::precondition("此发行版未授权 Codex 网页入口。"))?;
    }
    let sidebar = sidebar
        .with_gateway_policy(
            policy.managed_model_discovery,
            endpoints.allow_custom_endpoints,
        )
        .with_validation_protocol(policy.validation_protocol.clone())?
        .with_web_actions(web_actions)?
        .with_balance_helper(crate::commands::pinned_balance_helper(connections, addon)?);
    let badge_icon = portal
        .badge_icon_data_url
        .as_deref()
        .or(flavor.branding.logo_data_url.as_deref());
    let sidebar = sidebar.with_branding(
        &portal.display_name,
        badge_icon,
        flavor.branding.theme_accent.as_deref(),
    )?;
    Ok(Some(if assets.route_switch.is_some() {
        sidebar.with_route_switch(
            &flavor.flavor_id,
            endpoints.allow_custom_endpoints,
            endpoints.allowed_hosts,
        )
    } else {
        sidebar
    }))
}

struct Review {
    receipt: String,
    action: CodexAccountSidebarAction,
    asar_path: String,
    expires: Instant,
    digest: Option<String>,
}

#[derive(Default)]
pub struct CodexSidebarReviews(Mutex<Option<Review>>);

fn stale_review() -> WorkbenchError {
    WorkbenchError::precondition("账户侧栏预览已失效，请重新预览后确认。")
}

impl CodexSidebarReviews {
    fn lock(&self) -> Result<MutexGuard<'_, Option<Review>>, WorkbenchError> {
        self.0.lock().map_err(|_| stale_review())
    }

    pub(crate) fn start(
        &self,
        asar_path: &str,
        action: CodexAccountSidebarAction,
    ) -> Result<String, WorkbenchError> {
        let receipt = generate::<[u8; 16]>(&SystemRandom::new())
            .map_err(|_| WorkbenchError::unknown("账户侧栏预览凭证生成失败。"))?
            .expose();
        let receipt = hex::encode(receipt);
        *self.lock()? = Some(Review {
            receipt: receipt.clone(),
            asar_path: asar_path.to_owned(),
            action,
            expires: Instant::now() + Duration::from_secs(300),
            digest: None,
        });
        Ok(receipt)
    }

    pub(crate) fn publish(&self, receipt: &str, digest: String) -> Result<(), WorkbenchError> {
        let mut pending = self.lock()?;
        let review = pending
            .as_mut()
            .filter(|r| r.receipt == receipt && Instant::now() < r.expires)
            .ok_or_else(stale_review)?;
        review.digest = Some(digest);
        Ok(())
    }

    pub(crate) fn take(
        &self,
        asar_path: &str,
        action: CodexAccountSidebarAction,
        receipt: &str,
    ) -> Result<String, WorkbenchError> {
        let mut pending = self.lock()?;
        if !pending.as_ref().is_some_and(|r| {
            r.receipt == receipt
                && r.action == action
                && r.asar_path == asar_path
                && Instant::now() < r.expires
                && r.digest.is_some()
        }) {
            return Err(stale_review());
        }
        pending
            .take()
            .and_then(|r| r.digest)
            .ok_or_else(stale_review)
    }
}

#[cfg(test)]
mod tests {
    use super::{CodexAccountSidebarAction as Action, CodexSidebarReviews, Instant};

    #[test]
    fn receipts_are_bound_to_the_latest_prepared_action_and_target() {
        let reviews = CodexSidebarReviews::default();
        let older = reviews.start("first", Action::Install).unwrap();
        let latest = reviews.start("second", Action::Remove).unwrap();
        assert!(reviews.publish(&older, "stale".into()).is_err());
        assert!(reviews.take("second", Action::Remove, &latest).is_err());
        reviews.publish(&latest, "pinned".into()).unwrap();
        assert!(reviews.take("first", Action::Remove, &latest).is_err());
        assert!(reviews.take("second", Action::Install, &latest).is_err());
        assert_eq!(
            reviews.take("second", Action::Remove, &latest).unwrap(),
            "pinned"
        );
        assert!(reviews.take("second", Action::Remove, &latest).is_err());

        let expired = reviews.start("second", Action::Install).unwrap();
        reviews.publish(&expired, "pinned".into()).unwrap();
        reviews.lock().unwrap().as_mut().unwrap().expires = Instant::now();
        assert!(reviews.take("second", Action::Install, &expired).is_err());
    }
}
