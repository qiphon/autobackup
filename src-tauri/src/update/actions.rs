use serde::Deserialize;

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}
#[derive(Deserialize)]
struct Run {
    id: u64,
    run_number: u64,
    event: String,
    path: String,
    head_branch: Option<String>,
    head_sha: String,
    conclusion: Option<String>,
}
#[derive(Deserialize)]
struct Artifacts {
    artifacts: Vec<Artifact>,
}
#[derive(Deserialize)]
struct Artifact {
    id: u64,
    name: String,
    size_in_bytes: u64,
    digest: Option<String>,
    expired: bool,
    workflow_run: Option<Origin>,
}
#[derive(Deserialize)]
struct Origin {
    id: u64,
    repository_id: u64,
    head_repository_id: u64,
    head_sha: String,
}

pub(super) struct Choice {
    pub id: u64,
    pub build: u64,
    pub number: u64,
    pub size: u64,
    pub digest: String,
}

// A desktop failure must not hide a verified Android upload. Only accept artifacts
// belonging to this repository's own CI run, never a PR or similarly named workflow.
pub(super) fn select(
    runs: &[u8],
    artifacts: &[u8],
    branch: &str,
    name: &str,
    installed: u64,
) -> Result<Option<Choice>, String> {
    let runs: Runs = serde_json::from_slice(runs).map_err(|_| "无法解析 Actions 构建列表")?;
    let artifacts: Artifacts =
        serde_json::from_slice(artifacts).map_err(|_| "无法解析 Actions 产物列表")?;
    Ok(artifacts
        .artifacts
        .into_iter()
        .filter_map(|a| {
            let origin = a.workflow_run?;
            if origin.repository_id != 1491494118
                || origin.head_repository_id != origin.repository_id
                || origin.id <= installed
                || a.id == 0
                || a.expired
                || a.name != name
                || !(4..=536870912).contains(&a.size_in_bytes)
            {
                return None;
            }
            let run = runs.workflow_runs.iter().find(|r| {
                r.id == origin.id
                    && r.head_sha == origin.head_sha
                    && r.head_branch.as_deref() == Some(branch)
                    && matches!(r.event.as_str(), "push" | "workflow_dispatch")
                    && r.path == ".github/workflows/ci.yml"
                    && r.conclusion.as_deref() != Some("cancelled")
            })?;
            let digest = a.digest.as_deref()?.strip_prefix("sha256:")?;
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            Some(Choice {
                id: a.id,
                build: run.id,
                number: run.run_number,
                size: a.size_in_bytes,
                digest: digest.to_owned(),
            })
        })
        .max_by_key(|item| (item.build, item.id)))
}

pub(super) fn artifact_url(id: u64) -> String {
    format!("https://nightly.link/qiphon/autobackup/actions/artifacts/{id}.zip")
}

pub(super) fn archive_size(
    status: u16,
    range: Option<&str>,
    length: Option<u64>,
) -> Result<u64, String> {
    let size = match status {
        206 => range.and_then(|r| r.strip_prefix("bytes 0-0/")?.parse().ok()),
        200 => length,
        _ => None,
    };
    size.filter(|n| (4..=536870912).contains(n))
        .ok_or_else(|| "无法确认 Actions 产物大小".into())
}

fn web_artifact(html: &str, name: &str) -> Result<Option<(u64, String)>, String> {
    for row in html.split("data-artifact-id=\"").skip(1) {
        let (row, _) = row.split_once("</tr>").ok_or("产物列表不完整")?;
        if !row
            .split('>')
            .any(|s| s.split('<').next().unwrap_or("").trim() == name)
        {
            continue;
        }
        let id = row
            .split('"')
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&id| id > 0)
            .ok_or("产物编号无效")?;
        let digest = row
            .split_once(&format!("<code id=\"artifact-{id}-hash\""))
            .and_then(|(_, s)| {
                s.split_once('>')?
                    .1
                    .split_once("</code>")?
                    .0
                    .trim()
                    .strip_prefix("sha256:")
            })
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("产物 SHA-256 缺失或无效")?;
        return Ok(Some((id, digest.to_owned())));
    }
    Ok(None)
}

// During REST throttling, trust only GitHub's workflow listing and run page
// for identity and digest. The archive mirror supplies only the byte count.
pub(super) fn web_lookup(
    branch: &str,
    name: &str,
    installed: u64,
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
    probe: impl Fn(u64) -> Result<u64, String>,
) -> Result<Option<Choice>, String> {
    const INVALID: &str = "无法验证 GitHub Actions 页面";
    let mut url = url::Url::parse("https://github.com/qiphon/autobackup/actions/workflows/ci.yml")
        .map_err(|_| INVALID)?;
    url.query_pairs_mut()
        .append_pair("query", &format!("branch:{branch}"));
    let list = get(url.as_str())?;
    let data = std::str::from_utf8(&list)
        .map_err(|_| INVALID)?
        .split_once("data-target=\"react-app.embeddedData\">")
        .ok_or(INVALID)?
        .1
        .split_once("</script>")
        .ok_or(INVALID)?
        .0;
    let data: serde_json::Value = serde_json::from_str(data).map_err(|_| INVALID)?;
    let runs = data
        .pointer("/payload/workflowRunsRoute/workflowRuns")
        .and_then(|v| v.as_array())
        .ok_or(INVALID)?;
    let reference = format!("refs/heads/{branch}");
    let mut candidates = Vec::new();
    for run in runs {
        if run["workflowFilePath"] != ".github/workflows/ci.yml"
            || run["workflowName"] != "AutoBackup CI"
            || run["branch"]["name"] != reference
            || run["description"]["action"] != "pushed"
            || run["state"]["conclusion"] == "WORKFLOW_RUN_CONCLUSION_CANCELLED"
        {
            continue;
        }
        let build = run["id"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or(INVALID)?;
        if build <= installed {
            continue;
        }
        let number = run["runNumber"].as_u64().ok_or(INVALID)?;
        let commit = run["description"]["linkUrl"].as_str().ok_or(INVALID)?;
        if !commit
            .strip_prefix("/qiphon/autobackup/commit/")
            .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(INVALID.into());
        }
        candidates.push((build, number, commit));
    }
    candidates.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
    for &(build, number, commit) in candidates.iter().take(3) {
        let path = format!("/qiphon/autobackup/actions/runs/{build}");
        let page = get(&format!("https://github.com{path}"))?;
        let html = std::str::from_utf8(&page).map_err(|_| INVALID)?;
        if !html.contains(&format!("href=\"{commit}\""))
            || !html.contains(&format!("data-url=\"{path}/summary_partial\""))
        {
            return Err(INVALID.into());
        }
        if let Some((_, table)) = html.split_once(&format!("data-url=\"{path}/artifacts_partial\""))
            && let Some((id, digest)) = web_artifact(table, name)?
        {
            return Ok(Some(Choice {
                id,
                build,
                number,
                size: probe(id)?,
                digest,
            }));
        }
    }
    if candidates.len() > 3 {
        return Err("近期构建中未找到匹配的 Android 产物，请稍后再试".into());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn throttled_lookup_checks_run_and_variant() {
        let commit = format!("/qiphon/autobackup/commit/{}", "a".repeat(40));
        let run = json!({"id":"110","runNumber":7,"workflowName":"AutoBackup CI","workflowFilePath":".github/workflows/ci.yml","branch":{"name":"refs/heads/feat/x"},"description":{"linkUrl":commit,"action":"pushed"}});
        let mut cancelled = run.clone();
        cancelled["id"] = json!("111");
        cancelled["state"] = json!({"conclusion":"WORKFLOW_RUN_CONCLUSION_CANCELLED"});
        let list = json!({"payload":{"workflowRunsRoute":{"workflowRuns":[cancelled,run]}}});
        let hash = "b".repeat(64);
        let check = |branch, installed, digest: &str| {
            web_lookup(
                branch,
                "debug",
                installed,
                |url| {
                    if url.contains("/workflows/") {
                        return Ok(format!(
                            r#"<script data-target="react-app.embeddedData">{list}</script>"#
                        )
                        .into_bytes());
                    }
                    assert_eq!(url, "https://github.com/qiphon/autobackup/actions/runs/110");
                    let path = "/qiphon/autobackup/actions/runs/110";
                    Ok(format!(r#"<a href="{commit}"></a><div data-url="{path}/summary_partial"></div>
                <div data-url="{path}/artifacts_partial">
                <tr data-artifact-id="1"><span>debug-preview</span></tr>
                <tr data-artifact-id="2"><span> debug </span><code id="artifact-2-hash">sha256:{digest}</code></tr></div>"#).into_bytes())
                },
                |id| {
                    assert_eq!(id, 2);
                    archive_size(206, Some("bytes 0-0/1234"), Some(1))
                },
            )
        };
        let choice = check("feat/x", 109, &hash).unwrap().unwrap();
        assert_eq!(
            (choice.build, choice.number, choice.size, choice.digest),
            (110, 7, 1234, hash.clone())
        );
        assert!(check("main", 109, &hash).unwrap().is_none());
        assert!(check("feat/x", 110, &hash).unwrap().is_none());
        assert!(check("feat/x", 109, "").is_err());
        assert!(archive_size(206, None, Some(1)).is_err());
        assert!(archive_size(200, None, Some(536870913)).is_err());
        assert_eq!(archive_size(200, None, Some(1234)), Ok(1234));
    }
    #[test]
    fn filters_origin_channel_and_integrity() {
        let run = json!({"id":110,"head_sha":"abc","run_number":7,"event":"push","path":".github/workflows/ci.yml","head_branch":"feat/x","conclusion":"failure"});
        let artifact = json!({"id":888,"name":"preview","size_in_bytes":1234,"expired":false,
            "digest":format!("sha256:{}", "a".repeat(64)),
            "workflow_run":{"id":110,"repository_id":1491494118,"head_repository_id":1491494118,"head_sha":"abc"}});
        let check = |r: &serde_json::Value, a: &serde_json::Value, installed| {
            select(
                json!({"workflow_runs":[r]}).to_string().as_bytes(),
                json!({"artifacts":[a]}).to_string().as_bytes(),
                "feat/x",
                "preview",
                installed,
            )
            .unwrap()
        };
        let result = check(&run, &artifact, 109).unwrap();
        assert_eq!(
            (
                result.build,
                result.id,
                result.number,
                result.size,
                result.digest
            ),
            (110, 888, 7, 1234, "a".repeat(64))
        );
        assert!(check(&run, &artifact, 110).is_none());
        for (key, value) in [
            ("event", "pull_request"),
            ("head_branch", "main"),
            ("head_sha", "wrong"),
            ("path", "other"),
            ("conclusion", "cancelled"),
        ] {
            let mut r = run.clone();
            r[key] = json!(value);
            assert!(check(&r, &artifact, 109).is_none());
        }
        for (key, value) in [
            ("expired", json!(true)),
            ("digest", json!("sha256:bad")),
            ("name", json!("debug")),
            ("size_in_bytes", json!(0)),
        ] {
            let mut a = artifact.clone();
            a[key] = value;
            assert!(check(&run, &a, 109).is_none());
        }
        let mut fork = artifact.clone();
        fork["workflow_run"]["head_repository_id"] = json!(2);
        assert!(check(&run, &fork, 109).is_none());
    }
}
