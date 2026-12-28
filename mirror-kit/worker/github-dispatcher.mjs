// Clean-room Cloudflare Cron Worker that fans out GitHub Actions `workflow_dispatch` triggers.
// Avoids GitHub Actions built-in cron schedule drift (often 10-40 minutes delayed).
//
// Required Worker secret:
//   GITHUB_DISPATCH_TOKEN  (fine-grained PAT with Actions: Read & Write on the mirror repo)
// Required Worker variable:
//   DISPATCH_TARGETS       JSON array:
//     [{"repo":"owner/cca-app-mirror","workflow":"sync-mirror.yml","ref":"main"}]
//
// SPDX-License-Identifier: AGPL-3.0-only

const REPO_SEGMENT_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,99}$/;
const WORKFLOW_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/;
const REF_RE = /^[A-Za-z0-9._/-]{1,128}$/;

function isValidRepoSlug(repo) {
  const parts = repo.split("/");
  if (parts.length !== 2) return false;
  return parts.every((seg) => REPO_SEGMENT_RE.test(seg) && !seg.includes(".."));
}

export function parseDispatchTargets(rawJson) {
  const parsed = JSON.parse(String(rawJson || "[]"));
  if (!Array.isArray(parsed) || parsed.length === 0) {
    throw new Error("DISPATCH_TARGETS must be a non-empty JSON array.");
  }
  return parsed.map((item, idx) => {
    const repo = String(item?.repo || "").trim();
    const workflow = String(item?.workflow || "").trim();
    const ref = String(item?.ref || "main").trim();
    if (!isValidRepoSlug(repo)) throw new Error(`DISPATCH_TARGETS[${idx}].repo is invalid: ${repo}`);
    if (!WORKFLOW_RE.test(workflow) || workflow.includes("..")) {
      throw new Error(`DISPATCH_TARGETS[${idx}].workflow is invalid: ${workflow}`);
    }
    if (!REF_RE.test(ref) || ref.includes("..") || ref.startsWith("/") || ref.endsWith("/")) {
      throw new Error(`DISPATCH_TARGETS[${idx}].ref is invalid: ${ref}`);
    }
    return { repo, workflow, ref, inputs: item?.inputs && typeof item.inputs === "object" ? item.inputs : {} };
  });
}

export async function dispatchAllTargets(env, fetchImpl = globalThis.fetch) {
  const token = String(env?.GITHUB_DISPATCH_TOKEN || "").trim();
  if (!token) {
    throw new Error("GITHUB_DISPATCH_TOKEN secret is not configured.");
  }
  const targets = parseDispatchTargets(env?.DISPATCH_TARGETS);
  const results = [];

  for (const target of targets) {
    const url = `https://api.github.com/repos/${target.repo}/actions/workflows/${encodeURIComponent(target.workflow)}/dispatches`;
    const resp = await fetchImpl(url, {
      method: "POST",
      redirect: "error",
      signal: AbortSignal.timeout(45_000),
      headers: {
        Accept: "application/vnd.github+json",
        Authorization: `Bearer ${token}`,
        "User-Agent": "cca-mirror-dispatcher/1.0",
        "X-GitHub-Api-Version": "2022-11-28",
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        ref: target.ref,
        ...(Object.keys(target.inputs).length > 0 ? { inputs: target.inputs } : {}),
      }),
    });
    await resp.body?.cancel?.().catch(() => {});
    results.push({
      repo: target.repo,
      workflow: target.workflow,
      status: resp.status,
      ok: resp.status === 204 || resp.ok,
    });
  }
  return results;
}

export default {
  async scheduled(_event, env) {
    const results = await dispatchAllTargets(env);
    const failed = results.filter((r) => !r.ok);
    if (failed.length > 0) {
      throw new Error(`Workflow dispatch failed for ${failed.map((f) => `${f.repo}/${f.workflow}:${f.status}`).join(", ")}`);
    }
  },
};
