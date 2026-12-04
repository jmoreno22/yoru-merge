use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use git2::{ObjectType, Oid};
use serde_json::{json, Value};

use crate::commands::git::{git_path, validate_discard_id, validate_pathspec, GitCmd};
use crate::models::undo::{
    DiscardOperation, DiscardPreview, DiscardTarget, NotRecoverableFile, NotRecoverableReason,
};

/// Spec §6: a file above this is not kept.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Spec §6: the most one saved discard keeps in total.
pub const MAX_DISCARD_BYTES: u64 = 500 * 1024 * 1024;

const MANIFEST: &str = "manifest.json";
/// Copies live under `<id>/files/` so no repository path can shadow the manifest.
const COPIES: &str = "files";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Regular,
    /// A tracked file missing from the working tree: nothing to copy, but the
    /// manifest records it so a restore can delete it again.
    Deleted,
    /// A symlink, directory or other entry whose bytes a copy would not capture.
    NotRegular,
}

/// A working-tree file a discard is about to touch.
struct Candidate {
    /// Lossy repository-relative path with forward slashes: what the manifest and
    /// the messages show.
    rel: String,
    path: PathBuf,
    tracked: bool,
    valid_name: bool,
    kind: Kind,
    size: u64,
    executable: bool,
}

/// `YYYYMMDDTHHMMSSZ-NN`: UTC second plus a per-second counter.
pub fn format_id(now: DateTime<Utc>, counter: u32) -> String {
    format!("{}-{counter:02}", now.format("%Y%m%dT%H%M%SZ"))
}

/// Which files of `target` would not be kept, largest first, by whole-file size.
pub fn preview(worktree: &Path, target: &DiscardTarget) -> Result<DiscardPreview, String> {
    let candidates = candidates(worktree, target)?;
    let mut not_recoverable: Vec<NotRecoverableFile> = candidates
        .iter()
        .zip(verdicts(&candidates))
        .filter_map(|(c, reason)| {
            reason.map(|reason| NotRecoverableFile {
                path: c.rel.clone(),
                size: c.size,
                reason,
            })
        })
        .collect();
    not_recoverable.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    Ok(DiscardPreview { not_recoverable })
}

/// Writes `<git-dir>/yoru-merge/discards/<id>/` (copies + manifest) via `<id>.partial`
/// and returns the id. On any failure nothing is left behind and the error names the file.
pub fn write_saved_discard(
    worktree: &Path,
    operation: DiscardOperation,
    target: &DiscardTarget,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let candidates = candidates(worktree, target)?;
    let reasons = verdicts(&candidates);
    let store = store_dir(worktree)?;
    fs::create_dir_all(&store).map_err(|e| format!("cannot create the discard store: {e}"))?;

    let id = next_id(&store, now)?;
    let partial = store.join(format!("{id}.partial"));
    let written = stage(&partial, &id, operation, now, &candidates, &reasons)
        .and_then(|()| fs::rename(&partial, store.join(&id)).map_err(|e| e.to_string()));
    if let Err(message) = written {
        let _ = fs::remove_dir_all(&partial);
        return Err(message);
    }
    Ok(id)
}

/// Stamps each kept file's manifest entry with its fingerprint after git ran
/// (`null` when the file is gone).
pub fn record_post_fingerprints(worktree: &Path, id: &str) -> Result<(), String> {
    validate_discard_id(id)?;
    let folder = store_dir(worktree)?.join(id);
    let manifest_path = folder.join(MANIFEST);
    let raw = fs::read(&manifest_path).map_err(|e| format!("cannot read the manifest: {e}"))?;
    let mut manifest: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("corrupt manifest: {e}"))?;

    let files = manifest["files"]
        .as_array_mut()
        .ok_or("corrupt manifest: no file list")?;
    for entry in files.iter_mut().filter(|f| f["kept"] == true) {
        let rel = entry["path"].as_str().ok_or("corrupt manifest: no path")?;
        let path = inside_worktree(worktree, rel)?;
        entry["post_fingerprint"] = match Oid::hash_file(ObjectType::Blob, &path) {
            Ok(oid) => Value::String(oid.to_string()),
            Err(_) if !path.exists() => Value::Null,
            Err(e) => return Err(format!("cannot fingerprint {rel}: {e}")),
        };
    }

    let tmp = folder.join(format!("{MANIFEST}.tmp"));
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    write_synced(&tmp, &bytes).map_err(|e| format!("cannot write the manifest: {e}"))?;
    fs::rename(&tmp, &manifest_path).map_err(|e| format!("cannot write the manifest: {e}"))
}

fn store_dir(worktree: &Path) -> Result<PathBuf, String> {
    let git_dir = GitCmd::in_repo(&git_path(worktree))
        .args(["rev-parse", "--absolute-git-dir"])
        .run()?;
    Ok(Path::new(git_dir.trim())
        .join("yoru-merge")
        .join("discards"))
}

/// A manifest path as a file under the worktree; refuses anything that could leave it.
fn inside_worktree(worktree: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_pathspec(rel)?;
    let relative = Path::new(rel);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("{rel} is not a path inside the repository"));
    }
    Ok(worktree.join(relative))
}

fn next_id(store: &Path, now: DateTime<Utc>) -> Result<String, String> {
    let prefix = format_id(now, 0);
    let prefix = &prefix[..prefix.len() - 2];
    let taken = fs::read_dir(store)
        .map_err(|e| format!("cannot read the discard store: {e}"))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix(prefix)?.get(..2)?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0);
    if taken >= 99 {
        return Err("too many saved discards in the same second".into());
    }
    Ok(format_id(now, taken + 1))
}

fn stage(
    partial: &Path,
    id: &str,
    operation: DiscardOperation,
    now: DateTime<Utc>,
    candidates: &[Candidate],
    reasons: &[Option<NotRecoverableReason>],
) -> Result<(), String> {
    fs::create_dir_all(partial).map_err(|e| format!("cannot create the discard folder: {e}"))?;
    let mut entries = Vec::with_capacity(candidates.len());
    for (c, reason) in candidates.iter().zip(reasons) {
        let kept = reason.is_none();
        if kept && c.kind == Kind::Regular {
            copy_into(&c.path, &partial.join(COPIES).join(&c.rel))
                .map_err(|e| format!("cannot keep a copy of {}: {e}", c.rel))?;
        }
        entries.push(json!({
            "path": c.rel,
            "tracked": c.tracked,
            "executable": c.executable,
            "size": c.size,
            "deleted": c.kind == Kind::Deleted,
            "post_fingerprint": null,
            "kept": kept,
        }));
    }
    let manifest = json!({
        "version": 1,
        "id": id,
        "created_at": now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "operation": operation,
        "files": entries,
    });
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    write_synced(&partial.join(MANIFEST), &bytes)
        .map_err(|e| format!("cannot write the manifest: {e}"))
}

/// Byte-for-byte copy, flushed to disk. Done by hand rather than `fs::copy` because
/// flushing needs a writable handle, which a copied read-only attribute would deny.
fn copy_into(src: &Path, dest: &Path) -> io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut from = File::open(src)?;
    let mut to = File::create(dest)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    #[cfg(unix)]
    fs::set_permissions(dest, from.metadata()?.permissions())?;
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Why each candidate is not kept, in candidate order. A file over the per-file
/// limit goes first; then, while the rest exceeds the total, the largest goes.
fn verdicts(candidates: &[Candidate]) -> Vec<Option<NotRecoverableReason>> {
    let mut reasons: Vec<Option<NotRecoverableReason>> = candidates
        .iter()
        .map(|c| {
            if !c.valid_name {
                Some(NotRecoverableReason::UnsupportedName)
            } else if c.kind == Kind::NotRegular {
                Some(NotRecoverableReason::NotRegularFile)
            } else if c.size > MAX_FILE_BYTES {
                Some(NotRecoverableReason::FileTooLarge)
            } else {
                None
            }
        })
        .collect();

    let mut kept: Vec<usize> = (0..candidates.len())
        .filter(|&i| reasons[i].is_none())
        .collect();
    kept.sort_by_key(|&i| candidates[i].size);
    let mut total: u64 = kept.iter().map(|&i| candidates[i].size).sum();
    while total > MAX_DISCARD_BYTES {
        let Some(largest) = kept.pop() else { break };
        total -= candidates[largest].size;
        reasons[largest] = Some(NotRecoverableReason::DiscardTooLarge);
    }
    reasons
}

/// The regular files `target` names that exist in the working tree right now.
fn candidates(worktree: &Path, target: &DiscardTarget) -> Result<Vec<Candidate>, String> {
    let repo = git_path(worktree);
    let named: Vec<(String, PathBuf, bool, bool)> = match target {
        DiscardTarget::Files { files } => {
            for file in files {
                inside_worktree(worktree, file)?;
            }
            let tracked = tracked_among(&repo, files)?;
            files
                .iter()
                .map(|f| (f.clone(), PathBuf::from(f), true, tracked.contains(f)))
                .collect()
        }
        DiscardTarget::TrackedChanges => {
            let out = GitCmd::in_repo(&repo)
                .args(["diff", "--name-only", "-z", "HEAD", "--"])
                .output()?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
            }
            out.stdout
                .split(|&b| b == 0)
                .filter(|name| !name.is_empty())
                .map(|name| {
                    let (lossy, path, valid) = decode_name(name);
                    (lossy, path, valid, true)
                })
                .collect()
        }
    };

    let mut found = Vec::new();
    for (rel, relative, valid_name, tracked) in named {
        let path = worktree.join(relative);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if tracked {
                    found.push(Candidate {
                        rel,
                        path,
                        tracked,
                        valid_name,
                        kind: Kind::Deleted,
                        size: 0,
                        executable: false,
                    });
                }
                continue;
            }
            Err(e) => return Err(format!("cannot read {rel}: {e}")),
        };
        let regular = meta.is_file();
        found.push(Candidate {
            rel,
            path,
            tracked,
            valid_name,
            kind: if regular {
                Kind::Regular
            } else {
                Kind::NotRegular
            },
            size: meta.len(),
            executable: regular && is_executable(&meta),
        });
    }
    Ok(found)
}

fn tracked_among(
    repo: &str,
    files: &[String],
) -> Result<std::collections::HashSet<String>, String> {
    if files.is_empty() {
        return Ok(Default::default());
    }
    let out = GitCmd::in_repo(repo)
        .args(["--literal-pathspecs", "ls-files", "-z", "--"])
        .args(files)
        .run()?;
    Ok(out
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Lossy name, the exact path, and whether the name was valid UTF-8.
fn decode_name(raw: &[u8]) -> (String, PathBuf, bool) {
    match std::str::from_utf8(raw) {
        Ok(name) => (name.to_owned(), PathBuf::from(name), true),
        Err(_) => (
            String::from_utf8_lossy(raw).into_owned(),
            raw_path(raw),
            false,
        ),
    }
}

#[cfg(unix)]
fn raw_path(raw: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(raw))
}

#[cfg(not(unix))]
fn raw_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(raw).into_owned())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::PathBuf;

    use chrono::TimeZone;
    use serde_json::Value;

    use super::*;
    use crate::commands::git::test_support::{git_ok, init_empty_repo, init_repo, write_file};
    use crate::models::undo::NotRecoverableReason;

    const MB: u64 = 1024 * 1024;

    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 30).unwrap()
    }

    fn files(names: &[&str]) -> DiscardTarget {
        DiscardTarget::Files {
            files: names.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn store(repo: &str) -> PathBuf {
        Path::new(repo).join(".git/yoru-merge/discards")
    }

    fn manifest(repo: &str, id: &str) -> Value {
        let raw = fs::read(store(repo).join(id).join("manifest.json")).expect("manifest");
        serde_json::from_slice(&raw).expect("manifest json")
    }

    fn sparse(repo: &str, name: &str, len: u64) {
        File::create(Path::new(repo).join(name))
            .and_then(|f| f.set_len(len))
            .expect("sparse file");
    }

    /// Keeps `path` unreadable for as long as the returned guard lives.
    #[cfg(windows)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("lock file")
    }

    #[cfg(unix)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod");
    }

    #[test]
    fn the_id_is_the_utc_second_plus_a_two_digit_counter() {
        assert_eq!(format_id(noon(), 1), "20261204T101530Z-01");
        assert_eq!(format_id(noon(), 12), "20261204T101530Z-12");
    }

    #[test]
    fn a_complete_folder_and_manifest_exist_before_anything_is_discarded() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "line one\r\nline two\r\n");
        let before = fs::read(Path::new(&repo).join("a.txt")).unwrap();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["a.txt"]),
            noon(),
        )
        .expect("write");

        assert_eq!(id, "20261204T101530Z-01");
        let folder = store(&repo).join(&id);
        assert_eq!(
            fs::read(folder.join("files/a.txt")).unwrap(),
            before,
            "raw bytes"
        );
        assert!(!store(&repo).join(format!("{id}.partial")).exists());
        assert_eq!(fs::read(Path::new(&repo).join("a.txt")).unwrap(), before);

        let m = manifest(&repo, &id);
        assert_eq!(m["id"], id.as_str());
        assert_eq!(m["operation"], "discard_file");
        assert_eq!(m["created_at"], "2026-12-04T10:15:30Z");
        let entry = &m["files"][0];
        assert_eq!(entry["path"], "a.txt");
        assert_eq!(entry["tracked"], true);
        assert_eq!(entry["kept"], true);
        assert_eq!(entry["size"], before.len() as u64);
    }

    #[test]
    fn an_untracked_file_is_copied_and_marked_untracked() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "dir/new.txt", "fresh\n");

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["dir/new.txt"]),
            noon(),
        )
        .expect("write");

        assert_eq!(
            fs::read(store(&repo).join(&id).join("files/dir/new.txt")).unwrap(),
            b"fresh\n"
        );
        assert_eq!(manifest(&repo, &id)["files"][0]["tracked"], false);
    }

    #[test]
    fn two_discards_in_the_same_second_get_distinct_ids() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        let target = files(&["a.txt"]);
        let op = DiscardOperation::DiscardFile;

        let first = write_saved_discard(Path::new(&repo), op, &target, noon()).unwrap();
        let second = write_saved_discard(Path::new(&repo), op, &target, noon()).unwrap();

        assert_eq!(first, "20261204T101530Z-01");
        assert_eq!(second, "20261204T101530Z-02");
    }

    #[cfg(unix)]
    #[test]
    fn the_executable_bit_is_recorded_and_kept_on_the_copy() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo) = init_repo();
        write_file(&repo, "run.sh", "#!/bin/sh\n");
        let path = Path::new(&repo).join("run.sh");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["run.sh"]),
            noon(),
        )
        .unwrap();

        assert_eq!(manifest(&repo, &id)["files"][0]["executable"], true);
        let mode = fs::metadata(store(&repo).join(&id).join("files/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }

    #[test]
    fn a_copy_failure_names_the_file_and_leaves_no_folder_and_the_tree_untouched() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "ok.txt", "fine\n");
        write_file(&repo, "locked.txt", "cannot be read\n");
        let _guard = lock_against_reading(&Path::new(&repo).join("locked.txt"));

        let err = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["ok.txt", "locked.txt"]),
            noon(),
        )
        .expect_err("a file that cannot be copied must fail the whole write");

        assert!(
            err.contains("locked.txt"),
            "error must name the file: {err}"
        );
        let leftovers: Vec<_> = fs::read_dir(store(&repo))
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
        assert_eq!(
            fs::read(Path::new(&repo).join("ok.txt")).unwrap(),
            b"fine\n"
        );
    }

    #[test]
    fn a_file_over_fifty_megabytes_is_listed_not_kept_and_has_no_copy() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "small.txt", "tiny\n");
        sparse(&repo, "video.bin", MAX_FILE_BYTES + 1);

        let preview = preview(Path::new(&repo), &files(&["small.txt", "video.bin"])).unwrap();
        assert_eq!(preview.not_recoverable.len(), 1);
        let hit = &preview.not_recoverable[0];
        assert_eq!(hit.path, "video.bin");
        assert_eq!(hit.size, MAX_FILE_BYTES + 1);
        assert_eq!(hit.reason, NotRecoverableReason::FileTooLarge);

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["small.txt", "video.bin"]),
            noon(),
        )
        .unwrap();
        assert!(store(&repo).join(&id).join("files/small.txt").exists());
        assert!(!store(&repo).join(&id).join("files/video.bin").exists());
        let m = manifest(&repo, &id);
        let kept = |name: &str| {
            m["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == name)
                .map(|f| f["kept"].clone())
        };
        assert_eq!(kept("small.txt"), Some(Value::Bool(true)));
        assert_eq!(kept("video.bin"), Some(Value::Bool(false)));
    }

    #[test]
    fn a_file_of_exactly_fifty_megabytes_is_still_kept() {
        let (_dir, repo) = init_repo();
        sparse(&repo, "edge.bin", MAX_FILE_BYTES);

        let preview = preview(Path::new(&repo), &files(&["edge.bin"])).unwrap();

        assert!(preview.not_recoverable.is_empty());
    }

    #[test]
    fn files_beyond_the_five_hundred_megabyte_total_are_named_largest_first() {
        let (_dir, repo) = init_repo();
        // 10 x 40 + 45 + 48 = 493 MB fit; 49 and 50 push past 500 MB; 51 is over the file limit.
        let mut names: Vec<String> = (0..10).map(|n| format!("fit-{n}.bin")).collect();
        for name in &names {
            sparse(&repo, name, 40 * MB);
        }
        for (name, mb) in [
            ("fit-a.bin", 45),
            ("fit-b.bin", 48),
            ("over-c.bin", 49),
            ("over-d.bin", 50),
            ("huge-e.bin", 51),
        ] {
            sparse(&repo, name, mb * MB);
            names.push(name.to_owned());
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();

        let preview = preview(Path::new(&repo), &files(&refs)).unwrap();

        let got: Vec<_> = preview
            .not_recoverable
            .iter()
            .map(|f| (f.path.as_str(), f.size / MB, f.reason))
            .collect();
        assert_eq!(
            got,
            [
                ("huge-e.bin", 51, NotRecoverableReason::FileTooLarge),
                ("over-d.bin", 50, NotRecoverableReason::DiscardTooLarge),
                ("over-c.bin", 49, NotRecoverableReason::DiscardTooLarge),
            ]
        );
    }

    #[test]
    fn a_hunk_sized_change_to_a_big_tracked_file_reports_the_whole_file_size() {
        let (_dir, repo) = init_empty_repo();
        sparse(&repo, "big.dat", MAX_FILE_BYTES + MB);
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "big"]);
        let mut bytes = fs::read(Path::new(&repo).join("big.dat")).unwrap();
        bytes[0] = 1;
        fs::write(Path::new(&repo).join("big.dat"), bytes).unwrap();

        let preview = preview(Path::new(&repo), &files(&["big.dat"])).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].size, MAX_FILE_BYTES + MB);
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::FileTooLarge
        );
    }

    #[test]
    fn tracked_changes_preview_covers_modified_tracked_files_only() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        sparse(&repo, "untracked.bin", MAX_FILE_BYTES + 1);

        let preview = preview(Path::new(&repo), &DiscardTarget::TrackedChanges).unwrap();

        assert!(preview.not_recoverable.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_file_name_is_reported_as_not_recoverable() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let (_dir, repo) = init_empty_repo();
        let odd = Path::new(&repo).join(OsStr::from_bytes(b"caf\xe9.txt"));
        fs::write(&odd, "v1\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "odd"]);
        fs::write(&odd, "v2\n").unwrap();

        let preview = preview(Path::new(&repo), &DiscardTarget::TrackedChanges).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert!(preview.not_recoverable[0].path.contains("caf"));
        assert_eq!(preview.not_recoverable[0].size, 3);
    }

    #[test]
    fn a_root_manifest_json_is_kept_like_any_other_file() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "manifest.json", "{\"name\":\"app\"}\n");

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["manifest.json"]),
            noon(),
        )
        .unwrap();

        assert_eq!(
            fs::read(store(&repo).join(&id).join("files/manifest.json")).unwrap(),
            b"{\"name\":\"app\"}\n"
        );
        let m = manifest(&repo, &id);
        assert_eq!(m["id"], id.as_str());
        assert_eq!(m["files"][0]["path"], "manifest.json");
        assert_eq!(m["files"][0]["kept"], true);
    }

    #[test]
    fn a_tracked_file_deleted_in_the_tree_is_recorded_without_a_copy() {
        let (_dir, repo) = init_repo();
        fs::remove_file(Path::new(&repo).join("a.txt")).unwrap();

        let target = files(&["a.txt"]);
        assert!(preview(Path::new(&repo), &target)
            .unwrap()
            .not_recoverable
            .is_empty());
        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &target,
            noon(),
        )
        .unwrap();
        git_ok(&repo, &["checkout", "--", "a.txt"]);
        record_post_fingerprints(Path::new(&repo), &id).unwrap();

        assert!(!store(&repo).join(&id).join("files/a.txt").exists());
        let entry = &manifest(&repo, &id)["files"][0];
        assert_eq!(entry["path"], "a.txt");
        assert_eq!(entry["tracked"], true);
        assert_eq!(entry["deleted"], true);
        assert_eq!(entry["kept"], true);
        let expected = git_ok(&repo, &["hash-object", "--no-filters", "a.txt"]);
        assert_eq!(entry["post_fingerprint"], expected.as_str());
    }

    #[test]
    fn a_missing_untracked_file_is_not_recorded() {
        let (_dir, repo) = init_repo();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["never-existed.txt"]),
            noon(),
        )
        .unwrap();

        assert!(manifest(&repo, &id)["files"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_directory_is_reported_as_not_a_regular_file() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "dir/inner.txt", "x\n");

        let preview = preview(Path::new(&repo), &files(&["dir"])).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].path, "dir");
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::NotRegularFile
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_reported_as_not_a_regular_file_and_has_no_copy() {
        let (_dir, repo) = init_repo();
        std::os::unix::fs::symlink("a.txt", Path::new(&repo).join("link")).unwrap();
        let target = files(&["link"]);

        let preview = preview(Path::new(&repo), &target).unwrap();
        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].path, "link");
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::NotRegularFile
        );

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &target,
            noon(),
        )
        .unwrap();
        assert!(!store(&repo).join(&id).join("files/link").exists());
        assert_eq!(manifest(&repo, &id)["files"][0]["kept"], false);
    }

    #[test]
    fn post_fingerprints_hash_the_current_file_and_are_null_for_a_removed_one() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        write_file(&repo, "gone.txt", "bye\n");
        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["a.txt", "gone.txt"]),
            noon(),
        )
        .unwrap();
        git_ok(&repo, &["checkout", "--", "a.txt"]);
        fs::remove_file(Path::new(&repo).join("gone.txt")).unwrap();

        record_post_fingerprints(Path::new(&repo), &id).unwrap();

        let m = manifest(&repo, &id);
        let field = |name: &str| {
            m["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == name)
                .map(|f| f["post_fingerprint"].clone())
        };
        let expected = git_ok(&repo, &["hash-object", "--no-filters", "a.txt"]);
        assert_eq!(field("a.txt"), Some(Value::String(expected)));
        assert_eq!(field("gone.txt"), Some(Value::Null));
    }
}
