//! Tag lifecycle. A tag with a message becomes an annotated tag object;
//! without one it stays a lightweight ref.

use tauri::{AppHandle, Manager};

use super::branch_ops::resolve_rev;
use super::git::{
    validate_message, validate_ref, validate_remote_name, validate_repo_path, validate_revision,
    GitCmd,
};
use crate::undo::{recorded, JournalEntry, OperationKind, RefPosition, StackEvents, UndoJournals};

fn create_tag_inner(
    path: &str,
    name: &str,
    target: Option<&str>,
    message: Option<&str>,
) -> Result<(), String> {
    let mut args: Vec<&str> = vec!["tag"];
    if let Some(message) = message {
        args.extend(["-a", "-m", message]);
    }
    args.push(name);
    if let Some(target) = target {
        args.push(target);
    }
    GitCmd::in_repo(path).args(&args).run().map(|_| ())
}

fn delete_tag_inner(path: &str, name: &str) -> Result<(), String> {
    GitCmd::in_repo(path)
        .args(["tag", "-d", name])
        .run()
        .map(|_| ())
}

/// Fully-qualified so a branch of the same name can never win the lookup.
fn push_tag_inner(path: &str, remote: &str, name: &str) -> Result<(), String> {
    GitCmd::in_repo(path)
        .args(["push", remote, &format!("refs/tags/{name}")])
        .run()
        .map(|_| ())
}

fn delete_remote_tag_inner(path: &str, remote: &str, name: &str) -> Result<(), String> {
    GitCmd::in_repo(path)
        .args(["push", remote, "--delete", &format!("refs/tags/{name}")])
        .run()
        .map(|_| ())
}

#[tauri::command]
pub async fn create_tag(
    path: String,
    name: String,
    target: Option<String>,
    message: Option<String>,
) -> Result<(), String> {
    validate_repo_path(&path)?;
    validate_ref(&name)?;
    if let Some(target) = target.as_deref() {
        validate_revision(target)?;
    }
    if let Some(message) = message.as_deref() {
        validate_message(message)?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        create_tag_inner(&path, &name, target.as_deref(), message.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_tag(app: AppHandle, path: String, name: String) -> Result<(), String> {
    validate_repo_path(&path)?;
    validate_ref(&name)?;
    tauri::async_runtime::spawn_blocking(move || {
        delete_tag_recorded(&app.state::<UndoJournals>(), &app, &path, &name)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn push_tag(path: String, remote: String, name: String) -> Result<(), String> {
    validate_repo_path(&path)?;
    validate_remote_name(&remote)?;
    validate_ref(&name)?;
    tauri::async_runtime::spawn_blocking(move || push_tag_inner(&path, &remote, &name))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_remote_tag(path: String, remote: String, name: String) -> Result<(), String> {
    validate_repo_path(&path)?;
    validate_remote_name(&remote)?;
    validate_ref(&name)?;
    tauri::async_runtime::spawn_blocking(move || delete_remote_tag_inner(&path, &remote, &name))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn delete_tag_recorded(
    journals: &UndoJournals,
    events: &impl StackEvents,
    path: &str,
    name: &str,
) -> Result<(), String> {
    recorded(journals, events, path, || {
        let refname = format!("refs/tags/{name}");
        let object = resolve_rev(path, &refname);
        let commit = resolve_rev(path, &format!("{refname}^{{commit}}"));
        if let Err(message) = delete_tag_inner(path, name) {
            return (Err(message), None);
        }
        let mut entry = JournalEntry::new(
            OperationKind::TagDelete,
            &format!("Delete tag {name}"),
            vec![RefPosition {
                name: refname,
                before: commit.clone(),
                after: None,
            }],
        );
        // A lightweight tag's object is the commit itself; only an annotated tag has one of its own.
        if let Some(object) = object.filter(|o| Some(o) != commit.as_ref()) {
            entry = entry.with_tag_object(&object);
        }
        (Ok(()), Some(entry))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::history::testutil::{
        commit_file, git_ok, init_empty_repo, init_remote_and_clone, init_repo,
    };

    fn tag_names(repo: &str) -> String {
        git_ok(
            repo,
            &["for-each-ref", "--format=%(refname:short)", "refs/tags"],
        )
    }

    #[test]
    fn a_message_makes_the_tag_annotated() {
        let (_dir, repo) = init_repo();

        create_tag_inner(&repo, "light", None, None).unwrap();
        create_tag_inner(&repo, "heavy", None, Some("release notes")).unwrap();

        assert_eq!(
            git_ok(&repo, &["cat-file", "-t", "refs/tags/light"]),
            "commit"
        );
        assert_eq!(git_ok(&repo, &["cat-file", "-t", "refs/tags/heavy"]), "tag");
    }

    #[test]
    fn tags_a_specific_target() {
        let (_dir, repo) = init_empty_repo();
        commit_file(&repo, "file.txt", "one\n", "one");
        let first = git_ok(&repo, &["rev-parse", "HEAD"]);
        commit_file(&repo, "file.txt", "two\n", "two");

        create_tag_inner(&repo, "v0", Some(&first), None).unwrap();
        assert_eq!(git_ok(&repo, &["rev-parse", "v0^{commit}"]), first);
    }

    #[test]
    fn deletes_a_local_tag() {
        let (_dir, repo) = init_repo();
        create_tag_inner(&repo, "v1", None, None).unwrap();
        delete_tag_inner(&repo, "v1").unwrap();
        assert!(tag_names(&repo).is_empty());
        assert!(delete_tag_inner(&repo, "v1").is_err());
    }

    #[test]
    fn pushes_and_deletes_a_tag_on_a_remote() {
        let (remote, _clone, repo) = init_remote_and_clone();
        let remote_path = remote.path().to_str().expect("non-UTF-8 path").to_string();
        create_tag_inner(&repo, "v1", None, Some("first release")).unwrap();

        push_tag_inner(&repo, "origin", "v1").unwrap();
        assert_eq!(tag_names(&remote_path), "v1");

        delete_remote_tag_inner(&repo, "origin", "v1").unwrap();
        assert!(tag_names(&remote_path).is_empty());
        // Deleting on the remote leaves the local tag alone.
        assert_eq!(tag_names(&repo), "v1");
    }

    #[test]
    fn unicode_tag_names_round_trip() {
        let (_dir, repo) = init_repo();
        create_tag_inner(&repo, "versión-ñ", None, Some("acentos")).unwrap();
        assert_eq!(tag_names(&repo), "versión-ñ");
        delete_tag_inner(&repo, "versión-ñ").unwrap();
        assert!(tag_names(&repo).is_empty());
    }
}

#[cfg(test)]
mod recording_tests {
    use std::path::Path;

    use super::*;
    use crate::commands::history::testutil::{git_ok, init_remote_and_clone, init_repo};
    use crate::undo::{JournalEntry, OperationKind, RecordedEvents, RefPosition};

    fn only_entry(journals: &UndoJournals, path: &str) -> JournalEntry {
        assert_eq!(journals.with(Path::new(path), |j| j.len()), 1);
        journals
            .with(Path::new(path), |j| j.undo_top_mut().cloned())
            .expect("the entry is on the undo half")
    }

    // AC-03
    #[test]
    fn deleting_an_annotated_tag_records_the_peeled_commit_and_the_tag_object() {
        let (_dir, repo) = init_repo();
        create_tag_inner(&repo, "v1", None, Some("release notes")).unwrap();
        let commit = git_ok(&repo, &["rev-parse", "v1^{commit}"]);
        let object = git_ok(&repo, &["rev-parse", "refs/tags/v1"]);
        assert_ne!(commit, object, "the tag must be annotated");
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        delete_tag_recorded(&journals, &events, &repo, "v1").unwrap();

        let entry = only_entry(&journals, &repo);
        assert_eq!(entry.kind, OperationKind::TagDelete);
        assert_eq!(entry.label, "Delete tag v1");
        assert_eq!(
            entry.refs,
            [RefPosition {
                name: "refs/tags/v1".into(),
                before: Some(commit),
                after: None,
            }]
        );
        assert_eq!(entry.tag_object, Some(object));
        let all = events.all();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].path, repo);
        assert_eq!(all[0].undo_label.as_deref(), Some("Delete tag v1"));
        assert_eq!(all[0].undo_kind, Some(OperationKind::TagDelete));
    }

    #[test]
    fn deleting_a_lightweight_tag_records_no_tag_object() {
        let (_dir, repo) = init_repo();
        create_tag_inner(&repo, "light", None, None).unwrap();
        let commit = git_ok(&repo, &["rev-parse", "HEAD"]);
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        delete_tag_recorded(&journals, &events, &repo, "light").unwrap();

        let entry = only_entry(&journals, &repo);
        assert_eq!(entry.label, "Delete tag light");
        assert_eq!(entry.refs[0].before.as_deref(), Some(commit.as_str()));
        assert_eq!(entry.tag_object, None);
    }

    #[test]
    fn a_failed_tag_delete_records_nothing() {
        let (_dir, repo) = init_repo();
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        let result = delete_tag_recorded(&journals, &events, &repo, "missing");

        assert!(result.is_err());
        assert_eq!(journals.with(Path::new(&repo), |j| j.len()), 0);
        assert!(events.all().is_empty());
    }

    // Spec §3: delete-both records only the local half.
    #[test]
    fn deleting_a_tag_on_a_remote_records_nothing() {
        let (_remote, _clone, repo) = init_remote_and_clone();
        create_tag_inner(&repo, "v1", None, Some("first release")).unwrap();
        push_tag_inner(&repo, "origin", "v1").unwrap();
        let (journals, events) = (UndoJournals::default(), RecordedEvents::default());

        delete_tag_recorded(&journals, &events, &repo, "v1").unwrap();
        delete_remote_tag_inner(&repo, "origin", "v1").unwrap();

        let entry = only_entry(&journals, &repo);
        assert_eq!(entry.label, "Delete tag v1");
        assert_eq!(events.all().len(), 1);
    }
}
