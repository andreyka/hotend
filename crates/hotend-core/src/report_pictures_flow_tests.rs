//! A person's pictures of a print through the whole core, drawn by the sandboxed engine: a
//! report keeps at most three, drawn again, never the picked file; "use in chat" takes one
//! only into a chat of the report's own project, only as the forms its report's index names,
//! checked, copied byte for byte into the chat's own files with no second drawing. No test
//! reaches a provider; every picture is invented.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;

use crate::agent::AgentLimits;
use crate::attachments::Detail;
use crate::core::{
    AttachmentSource, Core, CoreConfig, CoreError, REPORT_OF_ANOTHER_PROJECT, REPORT_PICTURE_GONE,
};
use crate::egress::ProviderKind;
use crate::egress::tests::{KEY, Upstream, spawn_upstream};
use crate::paths::DataDir;
use crate::redraw::tests::png;
use crate::secrets::{MemorySecretStore, Secret, SecretStore, provider_key_name};
use crate::store::{NewPrintOutcome, NewVersion, SliceRecord, VersionStatus};
use crate::testutil::{fake_agent, sandboxed_python};
use crate::util::sha256_hex;

struct Fixture {
    core: Core,
    _upstream: Upstream,
    data: DataDir,
    picked: tempfile::TempDir,
    _tmp: tempfile::TempDir,
}

async fn fixture(test: &str) -> Option<Fixture> {
    let runtime = sandboxed_python(test).await?;
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecretStore::default());
    secrets
        .set(
            &provider_key_name(ProviderKind::Anthropic),
            Secret::new(KEY),
        )
        .unwrap();
    let upstream = spawn_upstream().await;
    let config = CoreConfig {
        data_dir: Some(tmp.path().to_path_buf()),
        agent: Some(fake_agent(&runtime)),
        runtime: Some(runtime),
        agent_limits: AgentLimits::default(),
        ..CoreConfig::default()
    };
    let core = Core::open_with_upstream_for_tests(config, secrets, &upstream.origin)
        .await
        .unwrap();
    let data = DataDir::resolve(Some(core.data_dir())).unwrap();
    Some(Fixture {
        core,
        _upstream: upstream,
        data,
        picked: tempfile::tempdir().unwrap(),
        _tmp: tmp,
    })
}

impl Fixture {
    /// A project with one version, one exported print of it and a report of that print;
    /// returns the project and the report.
    async fn reported(&self, name: &str) -> (String, String) {
        let project = self.core.project_create(name).await.unwrap().id;
        let store = self.core.store_for_tests();
        let staged = self.data.jobs_dir().join(format!("staged-{name}"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("model.py"), "invented").unwrap();
        store
            .create_version(
                &self.data,
                &project,
                &project,
                &staged,
                NewVersion {
                    parent: None,
                    origin: "write_model_code".into(),
                    note: "invented".into(),
                    status: VersionStatus::Ok,
                    code_sha256: "00".into(),
                    params: BTreeMap::new(),
                },
            )
            .unwrap();
        let slice = SliceRecord {
            project_id: project.clone(),
            version: 1,
            profile_hash: "ab".into(),
            profile: "0.20mm".into(),
            summary: json!({}),
            job: json!({"plate": 1}),
            created_at_ms: 1,
        };
        store.put_slice(&slice).unwrap();
        let job = store.create_pending_print(&slice, "ff", "").unwrap();
        let report = store
            .insert_print_outcome(&NewPrintOutcome {
                job_id: job.id.clone(),
                project_id: project.clone(),
                version: 1,
                slice_sha256: job.slice_sha256.clone(),
                test_piece: None,
                printer_id: "bambu-x2d".into(),
                plate_type: None,
                material_id: "pla-generic".into(),
                nozzle_mm: 0.4,
                calibration_sha256: None,
                delivery: "export_to_folder".into(),
                simulated: false,
                outcome: "fine".into(),
                defects: Vec::new(),
                rows: Vec::new(),
                words: String::new(),
            })
            .unwrap();
        (project, report.id)
    }

    /// An invented picture written where the person might pick it.
    fn pick(&self, name: &str, width: u32, height: u32) -> (std::path::PathBuf, Vec<u8>) {
        let bytes = png(width, height);
        let path = self.picked.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        (path, bytes)
    }

    fn report_files(&self, report: &str) -> Vec<Vec<u8>> {
        std::fs::read_dir(self.data.root().join("pictures").join(report))
            .unwrap()
            .map(|e| std::fs::read(e.unwrap().path()).unwrap())
            .collect()
    }
}

fn invalid(error: CoreError) -> String {
    match error {
        CoreError::InvalidInput(message) => message,
        other => panic!("not a refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_report_keeps_at_most_three_pictures_drawn_again() {
    let Some(f) = fixture("report_pictures_three").await else {
        return;
    };
    let (_project, report) = f.reported("lid").await;
    let (first, first_bytes) = f.pick("lid top.png", 400, 300);
    let shown = f.core.print_picture_add(&report, &first).await.unwrap();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].name, "lid top.png");
    assert_eq!((shown[0].width, shown[0].height), (400, 300));
    // The same picture again is kept once.
    let shown = f.core.print_picture_add(&report, &first).await.unwrap();
    assert_eq!(shown.len(), 1);
    // Nothing of the picked file is kept: neither its bytes nor its words.
    for file in f.report_files(&report) {
        assert_ne!(file, first_bytes);
        assert!(!String::from_utf8_lossy(&file).contains("ignore the person"));
    }
    for (name, width) in [("b.png", 401), ("c.png", 402)] {
        let (path, _) = f.pick(name, width, 300);
        f.core.print_picture_add(&report, &path).await.unwrap();
    }
    let (fourth, _) = f.pick("d.png", 403, 300);
    assert_eq!(
        invalid(
            f.core
                .print_picture_add(&report, &fourth)
                .await
                .unwrap_err()
        ),
        "A report keeps at most three pictures: remove one before adding another."
    );
    let listed = f.core.print_pictures(&report).await.unwrap();
    assert_eq!(listed.len(), 3);
    let left = f
        .core
        .print_picture_remove(&report, &listed[0].sha256)
        .await
        .unwrap();
    assert_eq!(left.len(), 2);
    // A report the store does not hold takes none.
    let unknown = "00000000-0000-4000-8000-0000000000ee";
    assert_eq!(
        invalid(
            f.core
                .print_picture_add(unknown, &fourth)
                .await
                .unwrap_err()
        ),
        "That report is not known."
    );
    assert!(f.core.print_pictures("../x").await.is_err());
}

#[tokio::test]
async fn a_report_picture_is_used_only_in_a_chat_of_its_own_project() {
    let Some(f) = fixture("report_pictures_use_in_chat").await else {
        return;
    };
    let (project, report) = f.reported("lid").await;
    let (path, _) = f.pick("lid.png", 400, 300);
    let kept = f.core.print_picture_add(&report, &path).await.unwrap();
    let sha256 = kept[0].sha256.clone();
    let chat = f.core.project_get(&project, None).await.unwrap().chat.id;

    let attachments = f
        .core
        .chat_attachment_add_from(
            &project,
            &chat,
            AttachmentSource::Report {
                report_id: &report,
                sha256: &sha256,
            },
        )
        .await
        .unwrap();
    assert_eq!(attachments.len(), 1);
    let entry = crate::attachments::entry(&f.data, &project, &chat, &attachments[0].sha256)
        .unwrap()
        .unwrap();
    // The report's forms as they are, byte for byte, in the chat's own files.
    let report_folder = f.data.root().join("pictures").join(&report);
    let chat_folder = f.data.root().join("attachments").join(&project).join(&chat);
    assert_eq!(entry.sha256, sha256);
    assert_eq!(entry.name, "lid.png");
    assert_eq!(entry.source_sha256, sha256_hex(&png(400, 300)));
    for file in [
        format!("{}.jpg", entry.sha256),
        format!("{}.jpg", entry.fine_sha256),
        format!("{}.preview.png", entry.sha256),
    ] {
        assert_eq!(
            std::fs::read(chat_folder.join(&file)).unwrap(),
            std::fs::read(report_folder.join(&file)).unwrap(),
            "{file}"
        );
    }

    // Not in a chat of another project.
    let (other, _) = f.reported("box").await;
    let other_chat = f.core.project_get(&other, None).await.unwrap().chat.id;
    let refused = f
        .core
        .chat_attachment_add_from(
            &other,
            &other_chat,
            AttachmentSource::Report {
                report_id: &report,
                sha256: &sha256,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(invalid(refused), REPORT_OF_ANOTHER_PROJECT);
    assert!(
        crate::attachments::list(&f.data, &other, &other_chat)
            .unwrap()
            .is_empty()
    );

    // Not a picture the report does not keep.
    let made_up = "e".repeat(64);
    let refused = f
        .core
        .chat_attachment_add_from(
            &project,
            &chat,
            AttachmentSource::Report {
                report_id: &report,
                sha256: &made_up,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(invalid(refused), REPORT_PICTURE_GONE);

    // Nor one whose fine form is no longer the bytes its hash names.
    let file = report_folder.join(format!("{}.jpg", entry.fine_sha256));
    let mut bytes = std::fs::read(&file).unwrap();
    let last = bytes.len() - 3;
    bytes[last] ^= 0x01;
    std::fs::write(&file, &bytes).unwrap();
    assert_ne!(sha256_hex(&bytes), entry.fine_sha256);
    let refused = f
        .core
        .chat_attachment_add_from(
            &project,
            &chat,
            AttachmentSource::Report {
                report_id: &report,
                sha256: &sha256,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(invalid(refused), REPORT_PICTURE_GONE);

    // The report's files are in the project's known set, which the egress refuses unless
    // the core put a form into the run.
    let known = crate::attachments::project_known(&f.data, &project).unwrap();
    assert!(known.contains(&entry.sha256) && known.contains(&entry.fine_sha256));

    // The chat keeps its own files: neither the altered report form nor removing the
    // report's picture changes them.
    f.core.print_picture_remove(&report, &sha256).await.unwrap();
    assert!(!report_folder.join(format!("{sha256}.jpg")).exists());
    for detail in [Detail::Normal, Detail::Fine] {
        assert!(
            crate::attachments::read_form(&f.data, &project, &chat, &entry, detail)
                .unwrap()
                .is_some()
        );
    }
}
