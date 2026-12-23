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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
