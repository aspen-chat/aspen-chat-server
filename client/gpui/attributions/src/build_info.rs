//! What a build of the GPUI client says of itself in About Aspen: the commit it was built from,
//! whether the checkout had changes of its own, where its source is, and where mistakes in it are
//! reported, read as the TypeScript
//! client's attributions plugin reads them (`buildInfo` in
//! `client/packages/app/attributions/plugin.ts`).

use std::path::{Path, PathBuf};

/// The variables an image build is handed in place of a git checkout
/// (`deploy/docker/Dockerfile`).
pub const COMMIT_VARIABLE: &str = "ASPEN_BUILD_COMMIT";
pub const MODIFIED_VARIABLE: &str = "ASPEN_BUILD_MODIFIED";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// The commit, twelve characters of it; `None` outside a checkout with no commit given.
    pub commit: Option<String>,
    /// Whether the checkout's tracked files had changes.
    pub modified: bool,
    /// The project's repository, at the commit when the build has no changes of its own: a
    /// fork's build points at the fork.
    pub source: String,
    /// The project's issue tracker, where a mistake in the app or a translation is reported.
    pub issues: String,
    /// What the build script read, for `cargo::rerun-if-changed`: the client's `package.json`
    /// and, in a checkout, what git keeps of where `HEAD` is and what is staged.
    pub read: Vec<PathBuf>,
}

/// The build info of the checkout at `repository`, the repository's root.
pub fn read(repository: &Path) -> Result<BuildInfo, String> {
    let package = repository.join("client/package.json");
    let text = std::fs::read_to_string(&package)
        .map_err(|error| format!("{}: {error}", package.display()))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", package.display()))?;
    let project = json
        .get("repository")
        .and_then(serde_json::Value::as_str)
        .ok_or(format!("{} names no repository", package.display()))?
        .to_owned();
    let mut read = vec![package];
    let (commit, modified) = match checkout(repository, &mut read) {
        Some(found) => found,
        None => (
            std::env::var(COMMIT_VARIABLE)
                .ok()
                .filter(|commit| !commit.is_empty()),
            std::env::var(MODIFIED_VARIABLE).is_ok_and(|modified| modified == "true"),
        ),
    };
    let source = match &commit {
        Some(commit) if !modified => format!("{project}/tree/{commit}"),
        _ => project.clone(),
    };
    Ok(BuildInfo {
        commit,
        modified,
        source,
        issues: format!("{project}/issues"),
        read,
    })
}

/// The commit and whether tracked files changed, when `repository` is a git checkout.
fn checkout(repository: &Path, read: &mut Vec<PathBuf>) -> Option<(Option<String>, bool)> {
    let git = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(args)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    let modified = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    // HEAD names the branch, the branch's ref the commit (loose, or packed), and the index what
    // is staged; a worktree keeps its HEAD and index apart from the refs it shares.
    if let Some(git_dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        let git_dir = PathBuf::from(git_dir);
        read.push(git_dir.join("HEAD"));
        read.push(git_dir.join("index"));
    }
    if let Some(common) = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        let common = PathBuf::from(common);
        read.push(common.join("packed-refs"));
        if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
            read.push(common.join(branch));
        }
    }
    // Cargo runs a build script whose named file is missing on every build.
    read.retain(|path| path.exists());
    Some((Some(commit), modified))
}
