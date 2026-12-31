use super::*;

#[derive(Deserialize)]
pub struct Clipboard {
    source: String,
    items: Vec<Entry>,
    moving: bool,
}

#[derive(Default, Serialize, Debug)]
pub struct PasteReport {
    #[serde(flatten)]
    report: Report,
    moved: Vec<String>,
}

impl Clipboard {
    // Validate the entire selection before changing a single path. Path component
    // comparisons allow siblings such as "docs" and "docs-old".
    fn reserve(
        &self,
        view: &Browser,
        dir: &str,
        edits: &editing::Edits,
        id: u32,
    ) -> Res<transfer::Reservation> {
        if self.items.is_empty() || self.source == dir {
            return Err("Elige otra carpeta de destino.".into());
        }
        let mut paths = remote_paths(&self.source, &self.items)?;
        let targets = remote_paths(dir, &self.items)?;
        if paths.iter().any(|src| Path::new(dir).starts_with(src))
            || targets
                .iter()
                .any(|dest| Path::new(&self.source).starts_with(dest))
        {
            return Err("La selección y el destino se superponen. Elige otra carpeta.".into());
        }
        let mut names = std::collections::HashSet::new();
        for item in &self.items {
            if item.link || !names.insert(&item.name) {
                return Err("Selección no válida. Omite enlaces y nombres repetidos.".into());
            }
            ensure_idle(edits, id, &self.source, item)?;
            ensure_idle(edits, id, dir, item)?;
        }
        paths.extend(targets);
        view.transfers.paths.reserve(paths, true)
    }
}

#[tauri::command]
pub async fn paste_files(
    state: State<'_, Sessions>,
    edits: State<'_, editing::Edits>,
    id: u32,
    view: String,
    dir: String,
    clipboard: Clipboard,
    transfer_id: String,
    progress: Channel<transfer::Update>,
) -> Res<PasteReport> {
    let browser = browser(&state, id, &view)?;
    let _paths = clipboard.reserve(&browser, &dir, &edits, id)?;
    let ticket = browser.transfers.start(transfer_id)?;
    let name = join(&clipboard.source, &clipboard.items[0].name)?;
    progress
        .send(transfer::Update {
            name: name.clone(),
            ..Default::default()
        })
        .map_err(err)?;
    let Some(_slot) = ticket.acquire(&progress, &name).await? else {
        return Ok(PasteReport {
            report: Report {
                cancelled: true,
                ..Default::default()
            },
            ..Default::default()
        });
    };
    let remote = browser.connect().await?.controlled(&ticket);
    paste(&remote, &clipboard, &dir, &edits, id, Some(progress)).await
}

struct Plan {
    nodes: Vec<Node>,
    bytes: u64,
}

async fn paste(
    remote: &Remote,
    clip: &Clipboard,
    dir: &str,
    edits: &editing::Edits,
    id: u32,
    tx: Option<Channel<transfer::Update>>,
) -> Res<PasteReport> {
    let mut result = PasteReport::default();
    let mut plans = Vec::new();
    let mut count = 0;
    let mut total = 0u64;
    remote.check_dir(&clip.source).await?;
    remote.check_dir(dir).await?;
    for item in &clip.items {
        let plan = if clip.moving {
            // Move whole directories by rename, including empty or unreadable children.
            Ok(vec![Node {
                parent: clip.source.clone(),
                entry: item.clone(),
            }])
        } else {
            snapshot(remote, &clip.source, item).await
        };
        let mut nodes = match plan {
            Ok(nodes) => nodes,
            Err(_) if remote.cancelled() => {
                result.report.cancelled = true;
                return Ok(result);
            }
            Err(e) => {
                result.report.record(&item.name, Err(e));
                continue;
            }
        };
        let original = nodes.len();
        nodes.retain(|n| !n.entry.link);
        result.report.skipped += original - nodes.len();
        let bytes = if clip.moving {
            0
        } else {
            nodes
                .iter()
                .filter(|n| !n.entry.dir)
                .map(|n| n.entry.bytes)
                .fold(0u64, u64::saturating_add)
        };
        total = total.saturating_add(bytes);
        count += nodes.len();
        plans.push(Plan { nodes, bytes });
    }
    let mut batch = Batch::new(true, remote_paths(dir, &clip.items)?.into_iter());
    remote.progress.start(tx, total, count);
    for plan in plans {
        let first = &plan.nodes[0];
        let item = &first.entry;
        let dest = join(dir, &item.name)?;
        remote.progress.begin(&dest);
        let outcome: Res<bool> = async {
            remote.check_dir(dir).await?;
            let mut old = remote.attrs(&dest).await?;
            let resolution;
            let mut target = dest.as_str();
            if let Some(attrs) = &old {
                batch.folder = item.dir;
                resolution = batch
                    .resolve(
                        remote,
                        Path::new(&dest),
                        if item.dir { plan.bytes } else { item.bytes },
                        attrs.file_type().is_file().then(|| attrs.len()),
                        true,
                    )
                    .await?;
                match &resolution {
                    Resolution::Skip => return Ok(false),
                    Resolution::Rename(path, _guard) => {
                        target = path.to_str().ok_or("Destino no válido.")?;
                        old = None;
                    }
                    Resolution::Overwrite => (),
                }
            }
            if edits.active(id, target) || edits.active(id, &first.path()?) {
                return Err("Finaliza la edición antes de continuar.".into());
            }
            remote.check_dir(dir).await?;
            remote.check_dir(&first.parent).await?;
            remote.check_entry(&first.path()?, item).await?;
            if clip.moving {
                // Never emulate a failed move with a recursive deletion.
                remote.publish_remote(&first.path()?, target, old).await?;
                result.moved.push(item.name.clone());
                remote.progress.finish();
            } else if item.dir {
                copy_tree(remote, &plan.nodes, target).await?;
            } else {
                remote
                    .copy_remote(&first.path()?, item, target, old)
                    .await?;
                remote.progress.finish();
            }
            Ok(true)
        }
        .await;
        match outcome {
            Ok(false) => {
                remote.progress.skip_many(plan.bytes, plan.nodes.len());
                result.report.skipped += 1;
            }
            Err(_) if remote.cancelled() => {
                result.report.cancelled = true;
                break;
            }
            other => result.report.record(&item.name, other.map(|_| ())),
        }
    }
    Ok(result)
}

async fn copy_tree(remote: &Remote, nodes: &[Node], dest: &str) -> Res<()> {
    let root = nodes[0].path()?;
    for node in nodes {
        let source = node.path()?;
        let suffix = source
            .strip_prefix(&root)
            .ok_or("Ruta de origen no válida.")?;
        let path = format!("{dest}{suffix}");
        let (parent, name) = path.rsplit_once('/').ok_or("Ruta de destino no válida.")?;
        let parent = if parent.is_empty() { "/" } else { parent };
        remote.progress.begin(&path);
        remote.check_dir(&node.parent).await?;
        remote.check_entry(&source, &node.entry).await?;
        if node.entry.dir {
            // Create only. Never merge into a directory that appeared after planning.
            remote.name_item(parent, None, name).await?;
        } else {
            remote.check_dir(parent).await?;
            remote
                .copy_remote(&source, &node.entry, &path, None)
                .await?;
        }
        remote.progress.finish();
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    async fn run(
        view: &Browser,
        clip: &Clipboard,
        dir: &str,
        choice: &'static str,
    ) -> Res<PasteReport> {
        let edits = editing::Edits::default();
        let _paths = clip.reserve(view, dir, &edits, 1)?;
        let ticket = view.transfers.start("paste".into())?;
        let remote = view.connect().await?.controlled(&ticket);
        let jobs = view.transfers.clone();
        let tx = Channel::new(move |payload| {
            if let tauri::ipc::InvokeResponseBody::Json(json) = payload {
                let data: serde_json::Value = serde_json::from_str(&json).unwrap();
                let q = &data["conflict"];
                if !q.is_null() {
                    assert_ne!(choice, "none");
                    if q["folder"] == true {
                        assert_eq!(q["replaceable"], false);
                    }
                    let answer = serde_json::json!({"choice":choice,"token":q["token"],"all":true});
                    jobs.answer("paste", serde_json::from_value(answer).unwrap())
                        .unwrap();
                }
            }
            Ok(())
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            paste(&remote, clip, dir, &edits, 1, Some(tx)),
        )
        .await
        .unwrap()
    }

    async fn round_trip(socket: &str) {
        let tmp = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&tmp).unwrap();
        let tmp = tmp.canonicalize().unwrap();
        let view = Browser::new("test".into(), socket.into());
        let remote = view.connect().await.unwrap();
        let base = if socket == "local-fixture" {
            tmp.to_string_lossy().into_owned()
        } else {
            remote.scan(".").await.unwrap().path
        };
        let name = Uuid::new_v4().to_string();
        let root = join(&base, &name).unwrap();
        let source = join(&root, "origin").unwrap();
        let target = join(&root, "target").unwrap();
        let moved = join(&root, "moved").unwrap();
        for dir in [
            &root,
            &source,
            &target,
            &moved,
            &format!("{source}/uno"),
            &format!("{source}/uno/empty"),
        ] {
            remote.ensure_folder(dir).await.unwrap();
        }
        let data: Vec<u8> = (0..1_150_015).map(|i| (i % 251) as u8).collect();
        let file = tmp.join("file");
        fs::write(&file, &data).unwrap();
        remote
            .upload(&file, &format!("{source}/uno/.prueba"), None)
            .await
            .unwrap();
        fs::write(&file, b"version 1").unwrap();
        remote
            .upload(&file, &format!("{source}/á [x]*.txt"), None)
            .await
            .unwrap();
        let mut clip = Clipboard {
            source: source.clone(),
            items: remote.children(&source).await.unwrap(),
            moving: false,
        };
        assert!(run(&view, &clip, &source, "none").await.is_err());
        assert!(run(&view, &clip, &format!("{source}/uno/empty"), "none")
            .await
            .is_err());
        let copy = run(&view, &clip, &target, "none").await.unwrap();
        assert_eq!(copy.report.done, 2, "{copy:?}");
        remote
            .download(&format!("{target}/uno/.prueba"), &file, true)
            .await
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), data);
        remote
            .check_dir(&format!("{target}/uno/empty"))
            .await
            .unwrap();
        let repeated = run(&view, &clip, &target, "rename").await.unwrap();
        assert_eq!(repeated.report.done, 2, "{repeated:?}");
        remote
            .check_dir(&format!("{target}/uno (1)/empty"))
            .await
            .unwrap();
        remote
            .download(&format!("{target}/á [x]* (1).txt"), &file, true)
            .await
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"version 1");
        clip.moving = true;
        let skipped = run(&view, &clip, &target, "skip").await.unwrap();
        assert_eq!(skipped.report.skipped, 2);
        assert!(skipped.moved.is_empty());
        assert_eq!(remote.children(&source).await.unwrap().len(), 2);
        let result = run(&view, &clip, &moved, "none").await.unwrap();
        assert_eq!(result.moved.len(), 2, "{result:?}");
        assert!(remote.children(&source).await.unwrap().is_empty());
        remote
            .download(&format!("{moved}/uno/.prueba"), &file, true)
            .await
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), data);
        fs::write(&file, b"new file").unwrap();
        remote
            .upload(&file, &format!("{moved}/á [x]*.txt"), None)
            .await
            .unwrap();
        clip.source = moved.clone();
        clip.items = remote
            .children(&moved)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| !e.dir)
            .collect();
        let replace = run(&view, &clip, &target, "overwrite").await.unwrap();
        assert_eq!(replace.moved.len(), 1, "{replace:?}");
        remote
            .download(&format!("{target}/á [x]*.txt"), &file, true)
            .await
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new file");
        let root_entry = remote
            .children(&base)
            .await
            .unwrap()
            .into_iter()
            .find(|e| e.name == name)
            .unwrap();
        delete_snapshot(
            &remote,
            &snapshot(&remote, &base, &root_entry).await.unwrap(),
        )
        .await
        .unwrap();
        fs::remove_dir_all(tmp).unwrap();
    }
    #[tokio::test]
    async fn remote_clipboard_round_trip() {
        round_trip("local-fixture").await;
    }
    #[tokio::test]
    #[ignore = "Usa el servidor SSH temporal"]
    async fn local_ssh_channel_clipboard() {
        round_trip(&std::env::var("PUERTO_SFTP_FIXTURE").unwrap()).await;
    }
}
