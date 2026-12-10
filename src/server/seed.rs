//! Exchange rig snapshots and their capture files with the browser.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use toanwood::{
    Result,
    preset::{
        CaptureImport, CaptureSource, IrImport, Library, NamImport, NamSize, ResourceRef,
        RigHistory, RigRevision, SignalGraph,
    },
};

#[derive(Serialize, Deserialize)]
struct Capture {
    name: String,
    bytes: usize,
    source: Option<CaptureSource>,
    size: Option<NamSize>,
}

#[derive(Serialize, Deserialize)]
struct CaptureFile {
    #[serde(flatten)]
    capture: Capture,
    file: usize,
}

#[derive(Serialize, Deserialize)]
struct Baseline {
    server: String,
    id: String,
    scene: usize,
    name: String,
    digest: String,
    revision: String,
}

#[derive(Serialize, Deserialize)]
struct Snapshot<T = CaptureFile> {
    graph: SignalGraph,
    captures: HashMap<String, T>,
}

#[derive(Serialize, Deserialize)]
struct Revision {
    id: String,
    parent: Option<String>,
    label: String,
    created_at: u64,
    #[serde(flatten)]
    snapshot: Snapshot,
}

#[derive(Serialize, Deserialize)]
struct History {
    current: String,
    revisions: Vec<Revision>,
}

#[derive(Serialize, Deserialize)]
struct Rig {
    name: String,
    #[serde(flatten)]
    snapshot: Snapshot,
    baseline: Option<Baseline>,
    history: History,
}

#[derive(Deserialize)]
struct Manifest {
    rigs: Vec<Rig>,
    files: Vec<usize>,
}

pub(super) struct Seed {
    library: Library,
    baselines: Vec<Option<Baseline>>,
}

struct IncomingFiles<'a> {
    files: Vec<&'a [u8]>,
    imported: HashMap<(usize, String, String), ResourceRef>,
}

impl<'a> IncomingFiles<'a> {
    fn new(sizes: Vec<usize>, mut bytes: &'a [u8]) -> Result<Self> {
        let mut pooled = Vec::with_capacity(sizes.len());
        for size in sizes {
            if !(1..=super::CAPTURE_LIMIT).contains(&size) {
                return Err("Invalid browser capture size".into());
            }
            let (file, rest) = bytes
                .split_at_checked(size)
                .ok_or("Missing browser capture bytes")?;
            pooled.push(file);
            bytes = rest;
        }
        if !bytes.is_empty() {
            return Err("Unexpected trailing browser capture data".into());
        }
        Ok(Self {
            files: pooled,
            imported: HashMap::new(),
        })
    }

    fn graph(&mut self, snapshot: Snapshot, library: &mut Library) -> Result<SignalGraph> {
        let Snapshot {
            mut graph,
            mut captures,
        } = snapshot;
        for node in &mut graph.nodes {
            node.resources.clear();
            let Some(CaptureFile { capture, file }) = captures.remove(&node.id) else {
                continue;
            };
            if capture.name.is_empty() || capture.name.len() > 1024 {
                return Err("Invalid browser capture file".into());
            }
            let slot = node
                .capture_slot()
                .ok_or("Browser capture refers to a non-capture effect")?;
            let bytes = self
                .files
                .get(file)
                .copied()
                .filter(|bytes| bytes.len() == capture.bytes)
                .ok_or("Missing browser capture file")?;
            let key = (
                file,
                node.kind.clone(),
                serde_json::to_string(&capture.source)?,
            );
            if let Some(reference) = self.imported.get(&key) {
                node.resources.push(reference.clone());
                continue;
            }
            let imported = if let Some(kind) = slot.ir() {
                CaptureImport::Ir(IrImport::read(&capture.name, kind, bytes)?)
            } else {
                CaptureImport::Nam(NamImport::read(&capture.name, bytes)?)
            };
            let reference = library.import_revision_capture(imported, capture.source);
            self.imported.insert(key, reference.clone());
            node.resources.push(reference);
        }
        if !captures.is_empty() {
            return Err("A browser capture has no effect node".into());
        }
        toanwood::graph::Graph::new_mono_input(&graph, library)?;
        Ok(graph)
    }

    fn history(&mut self, history: History, library: &mut Library) -> Result<RigHistory> {
        let mut seen = HashSet::new();
        let mut revisions = Vec::with_capacity(history.revisions.len());
        for entry in history.revisions {
            if entry.id.is_empty()
                || entry.id.len() > 128
                || entry.label.len() > 128
                || entry.created_at > 8_640_000_000_000_000
                || entry
                    .parent
                    .as_ref()
                    .is_some_and(|parent| !seen.contains(parent))
                || !seen.insert(entry.id.clone())
            {
                return Err("Invalid browser revision tree".into());
            }
            revisions.push(RigRevision {
                id: entry.id,
                parent: entry.parent,
                label: entry.label,
                created_at: entry.created_at,
                graph: self.graph(entry.snapshot, library)?,
            });
        }
        if !seen.contains(&history.current) {
            return Err("The browser revision is missing".into());
        }
        Ok(RigHistory {
            current: history.current,
            revisions,
        })
    }
}

impl Seed {
    pub fn read(body: &[u8]) -> Result<Self> {
        let (prefix, body) = body
            .split_first_chunk::<4>()
            .ok_or("Missing browser workspace manifest")?;
        let length = u32::from_le_bytes(*prefix) as usize;
        if length > super::WORKSPACE_MANIFEST_LIMIT {
            return Err("Browser workspace metadata is too large".into());
        }
        let (manifest, data) = body
            .split_at_checked(length)
            .ok_or("Missing browser workspace manifest")?;
        if data.len() > super::SEED_LIMIT {
            return Err("Browser workspace is too large".into());
        }
        let Manifest { rigs, files } = serde_json::from_slice(manifest)?;
        if rigs.is_empty() {
            return Err("The browser workspace has no rigs".into());
        }
        let mut files = IncomingFiles::new(files, data)?;
        let mut baselines = Vec::with_capacity(rigs.len());
        let mut library = Library::workspace();
        for (index, rig) in rigs.into_iter().enumerate() {
            baselines.push(rig.baseline);
            if index > 0 {
                library.new_rig();
            }
            library.rename_rig(index, &rig.name)?;
            let graph = files.graph(rig.snapshot, &mut library)?;
            let history = files.history(rig.history, &mut library)?;
            if !history
                .revisions
                .iter()
                .any(|revision| revision.id == history.current && revision.graph.same_audio(&graph))
            {
                return Err("The current browser revision differs from its rig".into());
            }
            library.restore_imported_rig(index, graph, history)?;
        }
        Ok(Self { library, baselines })
    }

    pub fn merge(&self, library: &mut Library, server: &str) -> Result<()> {
        let browser = &self.library;
        for (index, baseline) in self.baselines.iter().enumerate() {
            let incoming = fingerprint(browser, index, 0, server)?;
            let mapped = baseline
                .as_ref()
                .filter(|base| base.server == server)
                .and_then(|base| {
                    library
                        .presets
                        .iter()
                        .enumerate()
                        .find(|(index, preset)| {
                            preset.id == base.id && library.graph(*index, base.scene).is_ok()
                        })
                        .map(|(index, _)| index)
                        .map(|preset| (preset, base.scene, Some(base)))
                });
            let named = || {
                library
                    .presets
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(&incoming.name))
                    .map(|preset| (preset, 0, None))
            };
            if let Some((preset, scene, base)) = mapped.or_else(named) {
                let native = fingerprint(library, preset, scene, server)?;
                let take_incoming = base.is_some_and(|base| {
                    native.name == base.name
                        && native.digest == base.digest
                        && native.revision == base.revision
                        && (incoming.name != base.name
                            || incoming.digest != base.digest
                            || incoming.revision != base.revision)
                });
                let name = if take_incoming
                    && library
                        .find(&incoming.name)
                        .map_or(true, |other| other == preset)
                {
                    incoming.name
                } else {
                    native.name
                };
                library.merge_rig(browser, index, Some((preset, scene)), &name, take_incoming)?;
            } else {
                let mut name = incoming.name.clone();
                let mut count = 1;
                while library.find(&name).is_ok() {
                    name = format!("{} (Browser {count})", incoming.name);
                    count += 1;
                }
                library.merge_rig(browser, index, None, &name, true)?;
            }
        }
        Ok(())
    }
}

fn snapshot_with_captures<'a, T>(
    library: &'a Library,
    graph: &SignalGraph,
    mut attach: impl FnMut(&str, &'a [u8], Capture) -> T,
) -> Result<Snapshot<T>> {
    let mut graph = graph.clone();
    let mut captures = HashMap::new();
    for node in &mut graph.nodes {
        if let Some(reference) = node.resources.first() {
            let id = &reference.id;
            let bytes = library.resource(id)?;
            let (size, source) = library.node_capture(node).unwrap_or_default();
            captures.insert(
                node.id.clone(),
                attach(
                    id,
                    bytes,
                    Capture {
                        name: node.label.clone(),
                        bytes: bytes.len(),
                        source: source.cloned(),
                        size,
                    },
                ),
            );
        }
        node.resources.clear();
    }
    Ok(Snapshot { graph, captures })
}

fn fingerprint(library: &Library, preset: usize, scene: usize, server: &str) -> Result<Baseline> {
    let mut data = Vec::new();
    let snapshot = snapshot_with_captures(
        library,
        library.graph(preset, scene)?,
        |_, bytes, capture| {
            data.push(bytes);
            capture
        },
    )?;
    // Canonicalize parameter and capture maps before hashing their JSON.
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&serde_json::to_value(&snapshot)?)?);
    for bytes in data {
        hash.update(bytes);
    }
    let revision = library
        .history(preset, scene)
        .ok_or("The local rig history is missing")?
        .current
        .clone();
    let preset = &library.presets[preset];
    Ok(Baseline {
        server: server.into(),
        id: preset.id.clone(),
        scene,
        name: preset.name.clone(),
        digest: format!("{:x}", hash.finalize()),
        revision,
    })
}

#[derive(Default)]
struct OutgoingFiles<'a> {
    ids: HashMap<String, usize>,
    files: Vec<&'a [u8]>,
    bytes: usize,
}

impl<'a> OutgoingFiles<'a> {
    fn snapshot(&mut self, library: &'a Library, graph: &SignalGraph) -> Result<Snapshot> {
        let snapshot = snapshot_with_captures(library, graph, |id, data, capture| {
            let file = if let Some(file) = self.ids.get(id) {
                *file
            } else {
                let index = self.files.len();
                self.files.push(data);
                self.bytes += data.len();
                self.ids.insert(id.to_owned(), index);
                index
            };
            CaptureFile { capture, file }
        })?;
        if self.bytes > super::SEED_LIMIT {
            return Err("Local workspace is too large to copy to the browser".into());
        }
        Ok(snapshot)
    }
}

pub(super) fn export(library: &Library, stamp: super::Stamp, server: &str) -> Result<Vec<u8>> {
    let mut files = OutgoingFiles::default();
    let mut rigs = Vec::new();
    for preset in 0..library.presets.len() {
        let scene = if preset == stamp.preset {
            stamp.scene
        } else {
            0
        };
        let history = library
            .history(preset, scene)
            .ok_or("The local rig history is missing")?;
        let revisions = history
            .revisions
            .iter()
            .map(|entry| -> Result<Revision> {
                Ok(Revision {
                    id: entry.id.clone(),
                    parent: entry.parent.clone(),
                    label: entry.label.clone(),
                    created_at: entry.created_at,
                    snapshot: files.snapshot(library, &entry.graph)?,
                })
            })
            .collect::<Result<_>>()?;
        rigs.push(Rig {
            name: library.presets[preset].name.clone(),
            snapshot: files.snapshot(library, library.graph(preset, scene)?)?,
            baseline: Some(fingerprint(library, preset, scene, server)?),
            history: History {
                current: history.current.clone(),
                revisions,
            },
        });
    }
    let manifest = serde_json::to_vec(&serde_json::json!({
        "revision": stamp.revision, "preset": stamp.preset, "scene": stamp.scene, "rigs": rigs,
        "files": files.files.iter().map(|file| file.len()).collect::<Vec<_>>(),
    }))?;
    if manifest.len() > super::WORKSPACE_MANIFEST_LIMIT {
        return Err("Local workspace metadata is too large to copy to the browser".into());
    }
    let mut result = Vec::with_capacity(4 + manifest.len() + files.bytes);
    result.extend((manifest.len() as u32).to_le_bytes());
    result.extend(manifest);
    for data in files.files {
        result.extend(data);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn capture_bytes(library: &Library) -> Vec<&[u8]> {
        library
            .graph(0, 0)
            .unwrap()
            .nodes
            .iter()
            .flat_map(|node| &node.resources)
            .map(|reference| library.resource(&reference.id).unwrap())
            .collect()
    }

    fn browser_copy(library: &Library, edit: impl FnOnce(&mut Value)) -> Seed {
        let bytes = export(library, super::super::Stamp::default(), "local").unwrap();
        let prefix = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize + 4;
        let mut manifest: Value = serde_json::from_slice(&bytes[4..prefix]).unwrap();
        edit(&mut manifest["rigs"][0]);
        let manifest = serde_json::to_vec(&manifest).unwrap();
        let mut body = (manifest.len() as u32).to_le_bytes().to_vec();
        body.extend(manifest);
        body.extend(&bytes[prefix..]);
        Seed::read(&body).unwrap()
    }

    #[test]
    fn merges_divergent_histories_and_preserves_captures() {
        let mut native = Library::starter_workspace().unwrap();
        native
            .record_revision(0, 0, "native-root".into(), "Initial rig")
            .unwrap();
        let baseline = native.clone();

        let unchanged = browser_copy(&baseline, |_| {});
        native.rename_rig(0, "Local rename").unwrap();
        unchanged.merge(&mut native, "local").unwrap();
        assert_eq!(native.presets[0].name, "Local rename");
        assert_eq!(native.history(0, 0).unwrap().revisions.len(), 1);

        let edited = browser_copy(&baseline, |rig| {
            rig["graph"]["edges"][0]["gain"] = json!(0.5);
            rig["history"] = json!({
                "current": "browser-root",
                "revisions": [{
                    "id": "browser-root", "parent": null, "label": "Initial rig", "created_at": 1,
                    "graph": rig["graph"], "captures": rig["captures"],
                }],
            });
        });
        let mut unedited_native = baseline.clone();
        edited.merge(&mut unedited_native, "local").unwrap();
        assert_eq!(unedited_native.graph(0, 0).unwrap().edges[0].gain, 0.5);
        assert_eq!(unedited_native.presets.len(), 1);

        native.rename_rig(0, "Starter Overdrive").unwrap();
        let mut graph = native.graph(0, 0).unwrap().clone();
        graph.edges[0].gain = 0.75;
        native.replace_graph(0, 0, graph).unwrap();
        native
            .record_revision(0, 0, "native-edit".into(), "Graph edited")
            .unwrap();
        edited.merge(&mut native, "local").unwrap();
        edited.merge(&mut native, "local").unwrap();
        assert_eq!(native.presets.len(), 1);
        assert_eq!(native.graph(0, 0).unwrap().edges[0].gain, 0.75);
        let history = native.history(0, 0).unwrap();
        assert_eq!(
            history
                .revisions
                .iter()
                .filter(|entry| entry.parent.is_none())
                .count(),
            2
        );
        assert_eq!(history.revisions.len(), 3);
        assert_eq!(history.current, "native-edit");
        native.checkout_revision(0, 0, "browser-root").unwrap();
        assert_eq!(native.graph(0, 0).unwrap().edges[0].gain, 0.5);
        assert_eq!(capture_bytes(&baseline), capture_bytes(&native));
    }

    #[test]
    fn a_revision_keeps_its_capture_after_reopening_a_workspace() {
        let mut library = Library::starter_workspace().unwrap();
        library
            .record_revision(0, 0, "amp".into(), "Initial rig")
            .unwrap();
        library
            .replace_graph(0, 0, Library::workspace().graph(0, 0).unwrap().clone())
            .unwrap();
        library
            .record_revision(0, 0, "removed".into(), "Graph edited")
            .unwrap();
        let mut archive = std::io::Cursor::new(Vec::new());
        library.write_workspace(&mut archive, &0).unwrap();
        let (mut reopened, _): (Library, u8) = Library::read_workspace(archive).unwrap();
        reopened.checkout_revision(0, 0, "amp").unwrap();
        assert!(!capture_bytes(&reopened)[0].is_empty());
        reopened.checkout_revision(0, 0, "removed").unwrap();
        assert!(capture_bytes(&reopened).is_empty());
    }

    #[test]
    fn layout_saves_without_a_revision_and_survives_checkout_and_merge() {
        let mut native = Library::starter_workspace().unwrap();
        native
            .record_revision(0, 0, "root".into(), "Initial rig")
            .unwrap();
        let root_time = native.history(0, 0).unwrap().revisions[0].created_at;
        assert!(root_time > 0);

        let moved = browser_copy(&native, |rig| {
            rig["graph"]["nodes"][0]["position"] = json!({ "x": 80, "y": 40 });
        });
        moved.merge(&mut native, "local").unwrap();
        assert_eq!(
            native.graph(0, 0).unwrap().nodes[0].position.unwrap().x,
            80.0
        );
        assert_eq!(native.history(0, 0).unwrap().revisions.len(), 1);
        assert_eq!(
            native.history(0, 0).unwrap().revisions[0].created_at,
            root_time
        );

        let mut graph = native.graph(0, 0).unwrap().clone();
        graph.nodes[0].position.as_mut().unwrap().x = 180.0;
        assert!(!native.replace_graph(0, 0, graph.clone()).unwrap());
        native
            .record_revision(0, 0, "layout".into(), "Graph edited")
            .unwrap();
        assert_eq!(native.history(0, 0).unwrap().current, "root");
        graph.edges[0].gain = 0.5;
        assert!(native.replace_graph(0, 0, graph).unwrap());
        native
            .record_revision(0, 0, "gain".into(), "Graph edited")
            .unwrap();
        assert!(native.history(0, 0).unwrap().revisions[1].created_at >= root_time);
        native.checkout_revision(0, 0, "root").unwrap();
        assert_eq!(
            native.graph(0, 0).unwrap().nodes[0].position.unwrap().x,
            180.0
        );
        assert_eq!(native.graph(0, 0).unwrap().edges[0].gain, 1.0);
    }
}
