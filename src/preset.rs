use crate::{Result, effects::neural::PreparedNam};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    fs::File,
    io::{Cursor, Read, Seek, Write},
    path::Path,
    sync::{Arc, OnceLock},
};

const MAX_ENTRY: u64 = 32 * 1024 * 1024;

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub params: HashMap<String, f32>,
    #[serde(default)]
    pub resources: Vec<ResourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    #[serde(
        rename = "starterVariant",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub starter_variant: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}
fn yes() -> bool {
    true
}
impl Node {
    pub(crate) fn new(id: &str, kind: &str, label: &str, params: &[(&str, f32)]) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            label: label.into(),
            enabled: true,
            params: params
                .iter()
                .map(|(key, value)| ((*key).into(), *value))
                .collect(),
            resources: Vec::new(),
            position: None,
            starter_variant: None,
        }
    }

    pub fn capture_slot(&self) -> Option<RigSlot> {
        match self.kind.as_str() {
            "nam" => Some(RigSlot::Nam),
            "cab_ir" => Some(RigSlot::Cabinet),
            "reverb_ir" => Some(RigSlot::Reverb),
            _ => None,
        }
    }

    pub fn p(&self, key: &str, fallback: f32) -> f32 {
        self.params
            .get(key)
            .copied()
            .filter(|v| v.is_finite())
            .unwrap_or(fallback)
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct ResourceRef {
    #[serde(rename = "resourceId")]
    pub id: String,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    #[serde(rename = "fromPort", default)]
    pub from_port: usize,
    #[serde(rename = "toPort", default)]
    pub to_port: usize,
    #[serde(default = "unity")]
    pub gain: f32,
}
impl Edge {
    fn connect(from: &str, to: &str) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            from_port: 0,
            to_port: 0,
            gain: 1.0,
        }
    }
}
fn unity() -> f32 {
    1.0
}

#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct SignalGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}
impl SignalGraph {
    pub fn same_audio(&self, other: &Self) -> bool {
        self.edges == other.edges
            && self.nodes.len() == other.nodes.len()
            && self.nodes.iter().zip(&other.nodes).all(|(a, b)| {
                a.id == b.id
                    && a.kind == b.kind
                    && a.enabled == b.enabled
                    && a.params == b.params
                    && a.resources == b.resources
            })
    }

    pub(crate) fn chain(effects: impl IntoIterator<Item = Node>) -> Self {
        let nodes: Vec<_> = std::iter::once(Node::new("__input__", "input", "Input", &[]))
            .chain(effects)
            .chain(std::iter::once(Node::new(
                "__output__",
                "output",
                "Output",
                &[],
            )))
            .collect();
        let edges = nodes
            .windows(2)
            .map(|pair| Edge::connect(&pair[0].id, &pair[1].id))
            .collect();
        Self { nodes, edges }
    }
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Scene {
    pub id: String,
    pub title: String,
    pub graph: SignalGraph,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub graph: SignalGraph,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub histories: HashMap<usize, RigHistory>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RigHistory {
    pub current: String,
    pub revisions: Vec<RigRevision>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RigRevision {
    pub id: String,
    pub parent: Option<String>,
    pub label: String,
    pub created_at: u64,
    pub graph: SignalGraph,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct CaptureSource {
    pub provider: String,
    pub tone_id: u64,
    pub title: String,
    pub creator: String,
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<SourceModel>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct SourceModel {
    pub id: u64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Resource {
    id: String,
    #[serde(rename = "fileName")]
    file_name: String,
    #[serde(
        default,
        rename = "toanwoodSource",
        skip_serializing_if = "Option::is_none"
    )]
    source: Option<CaptureSource>,
}
#[derive(Deserialize, Serialize)]
struct Manifest<P> {
    presets: P,
    #[serde(default)]
    resources: Vec<Resource>,
}

pub struct NamImport {
    name: String,
    bytes: Arc<[u8]>,
    prepared: PreparedNam,
}

pub enum CaptureImport {
    Nam(NamImport),
    Ir(IrImport),
}

const NAM_SIZE_PARAM: &str = "namSize";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NamSize {
    #[default]
    Full,
    Lite,
}

impl NamSize {
    pub(crate) fn from_node(node: &Node) -> Self {
        if node.p(NAM_SIZE_PARAM, 1.0) == 0.0 {
            Self::Lite
        } else {
            Self::Full
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RigSlot {
    #[default]
    Nam,
    Cabinet,
    Reverb,
}
impl RigSlot {
    pub fn ir(self) -> Option<IrKind> {
        match self {
            Self::Cabinet => Some(IrKind::Cabinet),
            Self::Reverb => Some(IrKind::Reverb),
            Self::Nam => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IrKind {
    Cabinet,
    Reverb,
}
impl IrKind {
    fn effect(self) -> &'static str {
        match self {
            Self::Cabinet => "cab_ir",
            Self::Reverb => "reverb_ir",
        }
    }
}

pub struct IrImport {
    pub kind: IrKind,
    name: String,
    bytes: Arc<[u8]>,
}
impl IrImport {
    pub fn open(path: &Path, kind: IrKind) -> Result<Self> {
        let name = path
            .file_stem()
            .ok_or("IR file has no name")?
            .to_string_lossy();
        Self::read(&name, kind, File::open(path)?)
    }

    pub fn read(name: &str, kind: IrKind, reader: impl Read) -> Result<Self> {
        let bytes = read_capture(reader)?;
        crate::effects::convolution::load_ir(&bytes, kind == IrKind::Cabinet)?;
        Ok(Self {
            kind,
            name: name.into(),
            bytes: bytes.into(),
        })
    }
}

fn read_capture(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ENTRY {
        return Err("Capture file exceeds 32 MiB".into());
    }
    Ok(bytes)
}

impl NamImport {
    pub fn open(path: &Path) -> Result<Self> {
        let name = path
            .file_stem()
            .map(|name| name.to_string_lossy())
            .ok_or("Model file has no name")?;
        Self::read(&name, File::open(path)?)
    }

    pub fn read(name: &str, reader: impl Read) -> Result<Self> {
        let bytes = read_capture(reader)?;
        let prepared = PreparedNam::parse(&bytes)?;
        prepared.validate_import()?;
        Ok(Self {
            name: name.to_owned(),
            bytes: bytes.into(),
            prepared,
        })
    }
}

#[derive(Clone)]
struct CaptureResource {
    bytes: Arc<[u8]>,
    prepared: Arc<OnceLock<std::result::Result<PreparedNam, String>>>,
    source: Option<CaptureSource>,
}

#[derive(Clone)]
pub struct Library {
    pub presets: Vec<Preset>,
    resources: HashMap<String, CaptureResource>,
    revisions: HashMap<(usize, usize), u64>,
    edit_revision: u64,
    next_import: usize,
    next_rig: usize,
}
impl Library {
    pub fn workspace() -> Self {
        let mut library = Self::empty();
        library.new_rig();
        library
    }

    pub fn starter_workspace() -> Result<Self> {
        Self::from_nam(NamImport::read(
            "Starter Overdrive",
            &include_bytes!("../assets/starter-overdrive.nam")[..],
        )?)
    }

    fn empty() -> Self {
        Self {
            presets: Vec::new(),
            resources: HashMap::new(),
            revisions: HashMap::new(),
            edit_revision: 0,
            next_import: 0,
            next_rig: 0,
        }
    }

    pub fn new_rig(&mut self) -> usize {
        loop {
            self.next_rig += 1;
            let id = format!("rig-{}", self.next_rig);
            let name = format!("Rig {}", self.next_rig);
            if self.name_in_use(&id, None) || self.name_in_use(&name, None) {
                continue;
            }
            let index = self.presets.len();
            self.presets.push(Preset {
                id,
                name,

                scenes: Vec::new(),
                graph: SignalGraph::chain([]),
                histories: HashMap::new(),
            });
            self.edit_revision += 1;
            return index;
        }
    }

    pub fn copy_rig(&mut self, preset: usize) -> Result<usize> {
        let mut copy = self
            .presets
            .get(preset)
            .ok_or("Rig index out of range")?
            .clone();
        let base = format!("{} copy", copy.name);
        copy.name = base.clone();
        let mut number = 2;
        while self.name_in_use(&copy.name, None) {
            copy.name = format!("{base} {number}");
            number += 1;
        }
        loop {
            self.next_rig += 1;
            copy.id = format!("rig-{}", self.next_rig);
            if !self.name_in_use(&copy.id, None) {
                break;
            }
        }
        // Captures are immutable. Replacing one updates only the edited node's reference.
        copy.histories.clear();
        let index = self.presets.len();
        self.presets.push(copy);
        self.edit_revision += 1;
        Ok(index)
    }

    pub fn rename_rig(&mut self, preset: usize, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Enter a rig name".into());
        }
        let current = self.presets.get(preset).ok_or("Rig index out of range")?;
        if current.name == name {
            return Ok(());
        }
        if self.name_in_use(name, Some(preset)) {
            return Err("That rig name is already in use".into());
        }
        self.presets[preset].name = name.into();
        self.edit_revision += 1;
        Ok(())
    }

    fn name_in_use(&self, name: &str, except: Option<usize>) -> bool {
        self.presets.iter().enumerate().any(|(index, preset)| {
            Some(index) != except && (preset.name.eq_ignore_ascii_case(name) || preset.id == name)
        })
    }

    pub fn edit_revision(&self) -> u64 {
        self.edit_revision
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        Self::read_archive(&mut archive, false)
    }

    pub fn read_workspace<T: DeserializeOwned>(reader: impl Read + Seek) -> Result<(Self, T)> {
        let mut archive = zip::ZipArchive::new(reader)?;
        let state = serde_json::from_slice(&read_entry(&mut archive, "workspace.json")?)?;
        Ok((Self::read_archive(&mut archive, true)?, state))
    }

    pub fn write_workspace(&self, writer: impl Write + Seek, state: &impl Serialize) -> Result<()> {
        let mut archive = zip::ZipWriter::new(writer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut resources = Vec::with_capacity(self.resources.len());
        for (index, (id, resource)) in self.resources.iter().enumerate() {
            let file_name = format!("{index}.bin");
            archive.start_file(format!("resources/{file_name}"), options)?;
            archive.write_all(&resource.bytes)?;
            resources.push(Resource {
                id: id.clone(),
                file_name,
                source: resource.source.clone(),
            });
        }
        archive.start_file("presets.json", options)?;
        let manifest = serde_json::to_vec(&Manifest {
            presets: &self.presets,
            resources,
        })?;
        if manifest.len() as u64 > MAX_ENTRY {
            return Err("The rig history exceeds the workspace metadata limit".into());
        }
        archive.write_all(&manifest)?;
        archive.start_file("workspace.json", options)?;
        serde_json::to_writer(&mut archive, state)?;
        archive.finish()?;
        Ok(())
    }

    fn read_archive(
        archive: &mut zip::ZipArchive<impl Read + Seek>,
        workspace: bool,
    ) -> Result<Self> {
        if !workspace && archive.len() > 4096 {
            return Err("preset archive has too many entries".into());
        }
        let manifest: Manifest<Vec<Preset>> =
            serde_json::from_slice(&read_entry(archive, "presets.json")?)?;
        if manifest.presets.is_empty() {
            return Err("preset archive is empty".into());
        }
        let mut resources = HashMap::new();
        let mut files: HashMap<String, Arc<[u8]>> = HashMap::new();
        let mut total = 0usize;
        for resource in manifest.resources {
            let data = if workspace {
                match files.entry(resource.file_name) {
                    std::collections::hash_map::Entry::Occupied(entry) => Arc::clone(entry.get()),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let bytes = read_entry(archive, &format!("resources/{}", entry.key()))?;
                        Arc::clone(entry.insert(bytes.into()))
                    }
                }
            } else {
                let bytes = read_entry(archive, &format!("resources/{}", resource.file_name))?;
                total += bytes.len();
                if total > 256 * 1024 * 1024 {
                    return Err("archive resources exceed 256 MiB".into());
                }
                bytes.into()
            };
            resources.insert(
                resource.id,
                CaptureResource {
                    bytes: data,
                    prepared: Arc::default(),
                    source: if workspace { resource.source } else { None },
                },
            );
        }
        Ok(Self {
            presets: manifest.presets,
            resources,
            revisions: HashMap::new(),
            edit_revision: 0,
            next_import: 0,
            next_rig: 0,
        })
    }

    fn capture_id(&mut self) -> String {
        loop {
            self.next_import += 1;
            let id = format!("capture-{}", self.next_import);
            if !self.resources.contains_key(&id) && !self.presets.iter().any(|p| p.id == id) {
                return id;
            }
        }
    }

    fn store_capture_resource(&mut self, resource: CaptureResource) -> String {
        if let Some((id, _)) = self.resources.iter().find(|(_, existing)| {
            existing.source == resource.source && existing.bytes == resource.bytes
        }) {
            return id.clone();
        }
        let id = self.capture_id();
        self.resources.insert(id.clone(), resource);
        id
    }

    pub fn from_nam(import: NamImport) -> Result<Self> {
        let mut library = Self::empty();
        library.add_nam(import)?;
        Ok(library)
    }

    pub fn add_nam(&mut self, import: NamImport) -> Result<usize> {
        let index = self.new_rig();
        let preset = &mut self.presets[index];
        preset.name.clone_from(&import.name);
        preset.graph = SignalGraph::chain([Node::new("nam", "nam", &import.name, &[])]);
        self.set_node_capture(index, 0, "nam", CaptureImport::Nam(import), None, false)?;
        Ok(index)
    }

    pub fn append_ir(&mut self, preset: usize, scene: usize, import: IrImport) -> Result<()> {
        let kind = import.kind;
        let graph = self.graph_mut(preset, scene)?;
        let id = (0..=graph.nodes.len())
            .map(|index| format!("{}-{index}", kind.effect()))
            .find(|id| graph.nodes.iter().all(|node| node.id != *id))
            .expect("at most one ID for each existing node");
        graph
            .nodes
            .push(Node::new(&id, kind.effect(), &import.name, &[]));
        for edge in graph
            .edges
            .iter_mut()
            .filter(|edge| edge.to == "__output__")
        {
            edge.to.clone_from(&id);
        }
        graph.edges.push(Edge::connect(&id, "__output__"));
        self.set_node_capture(preset, scene, &id, CaptureImport::Ir(import), None, false)
    }

    pub fn graph(&self, preset: usize, scene: usize) -> Result<&SignalGraph> {
        let preset = self
            .presets
            .get(preset)
            .ok_or("Preset index out of range")?;
        if preset.scenes.is_empty() && scene == 0 {
            return Ok(&preset.graph);
        }
        Ok(&preset
            .scenes
            .get(scene)
            .ok_or("Scene index out of range")?
            .graph)
    }

    fn graph_mut(&mut self, preset: usize, scene: usize) -> Result<&mut SignalGraph> {
        let preset = self
            .presets
            .get_mut(preset)
            .ok_or("Preset index out of range")?;
        if preset.scenes.is_empty() && scene == 0 {
            return Ok(&mut preset.graph);
        }
        Ok(&mut preset
            .scenes
            .get_mut(scene)
            .ok_or("Scene index out of range")?
            .graph)
    }

    pub fn revision(&self, preset: usize, scene: usize) -> u64 {
        self.revisions.get(&(preset, scene)).copied().unwrap_or(0)
    }

    fn graph_changed(&mut self, preset: usize, scene: usize) {
        *self.revisions.entry((preset, scene)).or_default() += 1;
        self.edit_revision += 1;
    }

    pub fn history(&self, preset: usize, scene: usize) -> Option<&RigHistory> {
        self.presets.get(preset)?.histories.get(&scene)
    }

    pub fn record_revision(
        &mut self,
        preset: usize,
        scene: usize,
        id: String,
        label: &str,
    ) -> Result<()> {
        let graph = self.graph(preset, scene)?.clone();
        let history = self.presets[preset]
            .histories
            .entry(scene)
            .or_insert_with(|| RigHistory {
                current: String::new(),
                revisions: Vec::new(),
            });
        if history
            .revisions
            .iter()
            .any(|entry| entry.id == history.current && entry.graph.same_audio(&graph))
        {
            return Ok(());
        }
        let parent = (!history.current.is_empty()).then(|| history.current.clone());
        let created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        history.current = id.clone();
        history.revisions.push(RigRevision {
            id,
            parent,
            label: label.into(),
            created_at,
            graph,
        });
        self.edit_revision += 1;
        Ok(())
    }

    pub fn checkout_revision(&mut self, preset: usize, scene: usize, id: &str) -> Result<bool> {
        let history = self
            .history(preset, scene)
            .ok_or("This rig has no history")?;
        if history.current == id {
            return Ok(false);
        }
        let mut graph = history
            .revisions
            .iter()
            .find(|entry| entry.id == id)
            .ok_or("That rig revision is unavailable")?
            .graph
            .clone();
        let current = self.graph(preset, scene)?;
        let changed = !current.same_audio(&graph);
        let positions: HashMap<_, _> = current
            .nodes
            .iter()
            .map(|node| ((node.id.as_str(), node.kind.as_str()), node.position))
            .collect();
        for node in &mut graph.nodes {
            if let Some(position) = positions.get(&(node.id.as_str(), node.kind.as_str())) {
                node.position = *position;
            }
        }
        if changed {
            crate::graph::Graph::new_mono_input(&graph, self)?;
        }
        *self.graph_mut(preset, scene)? = graph;
        self.presets[preset]
            .histories
            .get_mut(&scene)
            .unwrap()
            .current = id.into();
        if changed {
            self.graph_changed(preset, scene);
        } else {
            self.edit_revision += 1;
        }
        Ok(changed)
    }

    fn prune_captures(&mut self) {
        let used: std::collections::HashSet<_> = self
            .presets
            .iter()
            .flat_map(|p| {
                std::iter::once(&p.graph)
                    .chain(p.scenes.iter().map(|s| &s.graph))
                    .chain(p.histories.values().flat_map(|history| {
                        history.revisions.iter().map(|revision| &revision.graph)
                    }))
            })
            .flat_map(|g| g.nodes.iter().flat_map(|n| &n.resources))
            .map(|r| r.id.as_str())
            .collect();
        self.resources.retain(|id, _| used.contains(id.as_str()));
    }

    /// Apply a graph edit while keeping capture references owned by the library.
    pub fn replace_graph(
        &mut self,
        preset: usize,
        scene: usize,
        mut graph: SignalGraph,
    ) -> Result<bool> {
        let previous = self.graph(preset, scene)?;
        for node in &mut graph.nodes {
            node.resources = previous
                .nodes
                .iter()
                .find(|old| old.id == node.id && old.kind == node.kind)
                .map(|old| old.resources.clone())
                .unwrap_or_default();
        }
        if previous == &graph {
            return Ok(false);
        }
        let changed = !previous.same_audio(&graph);
        if changed {
            crate::graph::Graph::new_mono_input(&graph, self)?;
        }
        *self.graph_mut(preset, scene)? = graph;
        if changed {
            self.prune_captures();
            self.graph_changed(preset, scene);
        } else {
            self.edit_revision += 1;
        }
        Ok(changed)
    }

    pub fn node_capture(&self, node: &Node) -> Option<(Option<NamSize>, Option<&CaptureSource>)> {
        let reference = node.resources.first()?;
        let resource = self.resources.get(&reference.id)?;
        let size = node
            .capture_slot()
            .filter(|slot| slot.ir().is_none())
            .and_then(|_| self.prepared_nam(&reference.id).ok())
            .filter(|model| model.is_slimmable())
            .map(|_| NamSize::from_node(node));
        Some((size, resource.source.as_ref()))
    }

    pub fn set_node_capture(
        &mut self,
        preset: usize,
        scene: usize,
        target: &str,
        capture: CaptureImport,
        source: Option<CaptureSource>,
        keep_size: bool,
    ) -> Result<()> {
        let slot = self
            .graph(preset, scene)?
            .nodes
            .iter()
            .find(|node| node.id == target)
            .and_then(Node::capture_slot)
            .ok_or("The capture effect no longer exists")?;
        let keep_size = keep_size
            && matches!(&capture, CaptureImport::Nam(model) if model.prepared.is_slimmable());
        let (name, resource) = match capture {
            CaptureImport::Nam(model) if slot.ir().is_none() => (
                model.name,
                CaptureResource {
                    bytes: model.bytes,
                    prepared: Arc::new(OnceLock::from(Ok(model.prepared))),
                    source,
                },
            ),
            CaptureImport::Ir(ir) if slot.ir() == Some(ir.kind) => (
                ir.name,
                CaptureResource {
                    bytes: ir.bytes,
                    prepared: Arc::default(),
                    source,
                },
            ),
            _ => return Err("The capture does not match this effect".into()),
        };
        let id = self.store_capture_resource(resource);
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == target)
            .expect("capture effect checked");
        if !keep_size {
            node.params.remove(NAM_SIZE_PARAM);
        }
        node.label = name;
        node.resources = vec![ResourceRef { id }];
        self.prune_captures();
        self.graph_changed(preset, scene);
        Ok(())
    }

    pub fn resource(&self, id: &str) -> Result<&[u8]> {
        self.resources
            .get(id)
            .map(|resource| resource.bytes.as_ref())
            .ok_or_else(|| format!("missing embedded resource {id}").into())
    }

    pub fn import_revision_capture(
        &mut self,
        capture: CaptureImport,
        source: Option<CaptureSource>,
    ) -> ResourceRef {
        let resource = match capture {
            CaptureImport::Nam(model) => CaptureResource {
                bytes: model.bytes,
                prepared: Arc::new(OnceLock::from(Ok(model.prepared))),
                source,
            },
            CaptureImport::Ir(ir) => CaptureResource {
                bytes: ir.bytes,
                prepared: Arc::default(),
                source,
            },
        };
        ResourceRef {
            id: self.store_capture_resource(resource),
        }
    }

    pub fn restore_imported_rig(
        &mut self,
        preset: usize,
        graph: SignalGraph,
        history: RigHistory,
    ) -> Result<()> {
        crate::graph::Graph::new_mono_input(&graph, self)?;
        *self.graph_mut(preset, 0)? = graph;
        self.presets[preset].histories.insert(0, history);
        self.graph_changed(preset, 0);
        Ok(())
    }

    /// Copy a graph and its captures from a separately loaded workspace.
    pub fn merge_rig(
        &mut self,
        source: &Self,
        preset: usize,
        target: Option<(usize, usize)>,
        name: &str,
        use_incoming_head: bool,
    ) -> Result<()> {
        let mut incoming = source
            .history(preset, 0)
            .ok_or("The imported rig history is missing")?
            .clone();
        let mut graph = source.graph(preset, 0)?.clone();
        let was_new = target.is_none();
        let (preset, scene) = target.unwrap_or_else(|| (self.new_rig(), 0));
        self.rename_rig(preset, name)?;
        let previous = self.history(preset, scene);
        let present: std::collections::HashSet<_> = previous
            .into_iter()
            .flat_map(|history| history.revisions.iter().map(|entry| entry.id.as_str()))
            .collect();
        let incoming_head = incoming.current.clone();
        incoming
            .revisions
            .retain(|entry| !present.contains(entry.id.as_str()));
        let take_graph = was_new || use_incoming_head;
        let mut copied = HashMap::new();
        for reference in incoming
            .revisions
            .iter_mut()
            .map(|entry| &mut entry.graph)
            .chain(take_graph.then_some(&mut graph))
            .flat_map(|graph| graph.nodes.iter_mut().flat_map(|node| &mut node.resources))
        {
            if let Some(id) = copied.get(&reference.id) {
                reference.id.clone_from(id);
            } else {
                let resource = source
                    .resources
                    .get(&reference.id)
                    .ok_or("Missing rig capture")?;
                let id = self.store_capture_resource(resource.clone());
                copied.insert(std::mem::replace(&mut reference.id, id.clone()), id);
            }
        }
        if take_graph && self.graph(preset, scene)? != &graph {
            let changed = !self.graph(preset, scene)?.same_audio(&graph);
            *self.graph_mut(preset, scene)? = graph;
            if changed {
                self.graph_changed(preset, scene);
            } else {
                self.edit_revision += 1;
            }
        }
        if !incoming.revisions.is_empty() {
            let histories = &mut self.presets[preset].histories;
            if let Some(existing) = histories.get_mut(&scene) {
                existing.revisions.append(&mut incoming.revisions);
            } else {
                histories.insert(scene, incoming);
            }
            self.edit_revision += 1;
        }
        if take_graph {
            let history = self.presets[preset].histories.get_mut(&scene).unwrap();
            if history.current != incoming_head {
                history.current = incoming_head;
                self.edit_revision += 1;
            }
        }
        self.prune_captures();
        Ok(())
    }
    pub(crate) fn prepared_nam(&self, id: &str) -> Result<&PreparedNam> {
        let resource = self
            .resources
            .get(id)
            .ok_or_else(|| format!("missing embedded resource {id}"))?;
        resource
            .prepared
            .get_or_init(|| PreparedNam::parse(&resource.bytes).map_err(|error| error.to_string()))
            .as_ref()
            .map_err(|error| error.clone().into())
    }
    pub fn find(&self, name: &str) -> Result<usize> {
        self.presets
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name) || p.id == name)
            .ok_or_else(|| {
                format!("unknown preset {name:?}; use list to see available presets").into()
            })
    }
}

fn read_entry(archive: &mut zip::ZipArchive<impl Read + Seek>, name: &str) -> Result<Vec<u8>> {
    let entry = archive.by_name(name)?;
    if entry.size() > MAX_ENTRY {
        return Err(format!("archive entry too large: {name}").into());
    }
    let mut data = Vec::new();
    entry.take(MAX_ENTRY + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_ENTRY {
        return Err("archive entry exceeded limit".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_mixer_only_sums_edges() {
        let mut mixer = Node::new(
            "mix",
            "mixer",
            "Mixer",
            &[
                ("mute_0", 1.0),
                ("pan_0", -1.0),
                ("level_0", 12.0),
                ("delay_0", 50.0),
            ],
        );
        mixer.enabled = false;
        let mut signal = SignalGraph::chain([mixer]);
        signal.edges[0].gain = 0.5;
        let library = Library::workspace();
        let mut graph = crate::graph::Graph::new(&signal, &library).unwrap();
        let input = [[0.4, 0.6]; crate::BLOCK];
        let mut output = [[0.0; 2]; crate::BLOCK];
        graph.process(&input, &mut output);
        assert_eq!(output, [[0.2, 0.3]; crate::BLOCK]);
    }

    #[test]
    fn archive_and_standalone_nam_use_the_same_budget() {
        let bytes = br#"{"version":"0.5.4","architecture":"WaveNet","config":{"layers":[
          {"input_size":1,"condition_size":1,"channels":2,"head_size":1,"kernel_size":3,
          "dilations":[100000],"activation":"Tanh","gated":false,"head_bias":true}
        ],"head_scale":1.0},"weights":[1.0]}"#;
        let expected = NamImport::read("Over budget", bytes.as_slice())
            .err()
            .unwrap();
        assert_eq!(expected.to_string(), "Unsupported NAM convolution history");
        let manifest = serde_json::json!({
            "presets": [{"id":"one","name":"One","graph": {
                "nodes": [
                    {"id":"__input__","type":"input","label":"Input"},
                    {"id":"test","type":"nam","label":"Test","resources":[{"resourceId":"model"}]},
                    {"id":"__output__","type":"output","label":"Output"}
                ],
                "edges": [{"from":"__input__","to":"test"},{"from":"test","to":"__output__"}]
            }}],
            "resources": [{"id":"model","fileName":"test.nam"}]
        });
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("presets.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        serde_json::to_writer(&mut writer, &manifest).unwrap();
        writer
            .start_file(
                "resources/test.nam",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
        let mut archive = zip::ZipArchive::new(writer.finish().unwrap()).unwrap();
        let library = Library::read_archive(&mut archive, false).unwrap();
        let error = crate::graph::Graph::new(library.graph(0, 0).unwrap(), &library)
            .err()
            .unwrap();
        assert!(error.to_string().ends_with(&expected.to_string()));
    }

    #[test]
    fn imported_nam_runs_through_the_preset_graph() {
        let file = &include_bytes!("../tests/data/test-model.nam")[..];
        let import = NamImport::read("Imported test model", file).unwrap();
        let library = Library::from_nam(import).unwrap();
        let index = 0;
        let preset = &library.presets[index];
        assert_eq!(library.find("Imported test model").unwrap(), index);
        let mut graph = crate::graph::Graph::new(&preset.graph, &library).unwrap();
        let input = std::array::from_fn(|i| [(i as f32 * 0.1).sin() * 0.1; 2]);
        let mut output = [[0.0; 2]; crate::BLOCK];
        for _ in 0..8 {
            graph.process(&input, &mut output);
        }
        assert!(output.iter().flatten().all(|sample| sample.is_finite()));
        assert!(output.iter().flatten().any(|sample| sample.abs() > 1e-6));
        assert_ne!(input, output);
        assert!(NamImport::read("Invalid", &b"bad model"[..]).is_err());
    }

    fn impulse(rate: u32, taps: &[[f32; 2]]) -> Vec<u8> {
        let mut storage = Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::new(&mut storage, spec).unwrap();
        for sample in taps.iter().flatten() {
            writer.write_sample(*sample).unwrap();
        }
        writer.finalize().unwrap();
        storage.into_inner()
    }

    #[test]
    fn copied_rig_preserves_captures_and_can_be_edited_after_reopening() {
        let model =
            NamImport::read("Head", &include_bytes!("../tests/data/test-model.nam")[..]).unwrap();
        let mut library = Library::from_nam(model).unwrap();
        let ir = impulse(48_000, &[[0.3; 2], [0.1, -0.1]]);
        library
            .append_ir(
                0,
                0,
                IrImport::read("Cab", IrKind::Cabinet, ir.as_slice()).unwrap(),
            )
            .unwrap();

        let copy = library.copy_rig(0).unwrap();
        assert_eq!(library.presets[copy].name, "Head copy");
        let revision = library.revision(copy, 0);
        library.rename_rig(copy, "  Night rig  ").unwrap();
        assert_eq!(library.revision(copy, 0), revision);
        assert!(library.rename_rig(copy, "head").is_err());

        let mut workspace = Cursor::new(Vec::new());
        library.write_workspace(&mut workspace, &copy).unwrap();
        workspace.set_position(0);
        let (mut reopened, selection): (Library, usize) =
            Library::read_workspace(workspace).unwrap();
        assert_eq!(selection, copy);
        assert_eq!(reopened.find("Night rig").unwrap(), copy);
        let mut graph = reopened.graph(copy, 0).unwrap().clone();
        let cab = graph
            .nodes
            .iter_mut()
            .find(|node| node.kind == "cab_ir")
            .unwrap();
        assert_eq!(cab.label, "Cab");
        assert!(reopened.node_capture(cab).is_some());
        let id = cab.id.clone();
        cab.enabled = false;
        reopened.replace_graph(copy, 0, graph).unwrap();
        reopened
            .set_node_capture(
                copy,
                0,
                &id,
                CaptureImport::Ir(
                    IrImport::read("Other cab", IrKind::Cabinet, ir.as_slice()).unwrap(),
                ),
                None,
                false,
            )
            .unwrap();
        let original = reopened.graph(0, 0).unwrap();
        let original_cab = original.nodes.iter().find(|node| node.id == id).unwrap();
        assert!(original_cab.enabled);
        assert_eq!(original_cab.label, "Cab");
        assert!(reopened.node_capture(original_cab).is_some());
        assert!(crate::graph::Graph::new(original, &reopened).is_ok());
    }

    #[test]
    fn appended_irs_keep_signal_order_when_a_capture_is_replaced() {
        let mut library = Library::starter_workspace().unwrap();
        let wav = impulse(48_000, &[[0.3; 2], [0.1, -0.1]]);
        for (name, kind) in [("Cab", IrKind::Cabinet), ("Room IR", IrKind::Reverb)] {
            library
                .append_ir(0, 0, IrImport::read(name, kind, wav.as_slice()).unwrap())
                .unwrap();
        }
        let graph = library.graph(0, 0).unwrap();
        let cab = graph
            .nodes
            .iter()
            .find(|node| node.kind == "cab_ir")
            .unwrap();
        let room = graph
            .nodes
            .iter()
            .find(|node| node.kind == "reverb_ir")
            .unwrap();
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == "nam" && edge.to == cab.id)
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == cab.id && edge.to == room.id)
        );
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == room.id && edge.to == "__output__")
        );

        let id = cab.id.clone();
        let edges = graph.edges.clone();
        library
            .set_node_capture(
                0,
                0,
                &id,
                CaptureImport::Ir(
                    IrImport::read("Other cab", IrKind::Cabinet, wav.as_slice()).unwrap(),
                ),
                None,
                false,
            )
            .unwrap();
        let graph = library.graph(0, 0).unwrap();
        assert!(graph.edges == edges);
        assert_eq!(
            graph.nodes.iter().find(|node| node.id == id).unwrap().label,
            "Other cab"
        );
        assert!(crate::graph::Graph::new(graph, &library).is_ok());
    }
}
