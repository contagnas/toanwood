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
const STOCK_AMP: &str = "__toanwood_stock_amp_";
const STOCK_ROOM: &str = "__toanwood_stock_room__";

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
    pub fn rig_slot(&self) -> Option<RigSlot> {
        RigSlot::ALL
            .into_iter()
            .find(|slot| self.id == slot.node_id())
    }

    fn new(id: &str, kind: &str, label: &str, params: &[(&str, f32)]) -> Self {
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
            "nam" => Some(RigSlot::Amp),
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

    fn chain(effects: impl IntoIterator<Item = Node>) -> Self {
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
    pub description: String,
    #[serde(default)]
    pub scenes: Vec<Scene>,
    #[serde(default)]
    pub graph: SignalGraph,
}

#[derive(Clone, Deserialize, Serialize)]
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

#[derive(Clone, Deserialize, Serialize)]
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
    #[serde(default, rename = "toanwoodNamKind")]
    kind: NamKind,
    #[serde(
        default,
        rename = "toanwoodSource",
        skip_serializing_if = "Option::is_none"
    )]
    source: Option<CaptureSource>,
}
#[derive(Deserialize)]
struct Manifest {
    presets: Vec<Preset>,
    #[serde(default)]
    resources: Vec<Resource>,
}

#[derive(Serialize)]
struct WorkspaceManifest<'a> {
    presets: &'a [Preset],
    resources: Vec<Resource>,
}

pub struct NamImport {
    name: String,
    description: String,
    bytes: Arc<[u8]>,
    prepared: PreparedNam,
    pub kind: NamKind,
}

pub enum CaptureImport {
    Nam(NamImport),
    Ir(IrImport),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NamKind {
    #[default]
    Unknown,
    Pedal,
    Head,
    AmpAndCab,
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
    Pedal,
    #[default]
    Amp,
    Cabinet,
    Reverb,
}
impl RigSlot {
    pub const ALL: [Self; 4] = [Self::Pedal, Self::Amp, Self::Cabinet, Self::Reverb];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pedal => "Pedal",
            Self::Amp => "Amp",
            Self::Cabinet => "Cabinet",
            Self::Reverb => "Reverb",
        }
    }

    pub fn ir(self) -> Option<IrKind> {
        match self {
            Self::Cabinet => Some(IrKind::Cabinet),
            Self::Reverb => Some(IrKind::Reverb),
            Self::Pedal | Self::Amp => None,
        }
    }

    fn node_id(self) -> &'static str {
        match self {
            Self::Pedal => "__toanwood_pedal__",
            Self::Amp => "__toanwood_amp__",
            Self::Cabinet => IrKind::Cabinet.node_id(),
            Self::Reverb => IrKind::Reverb.node_id(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IrKind {
    Cabinet,
    Reverb,
}
impl IrKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cabinet => "Cabinet IR",
            Self::Reverb => "Reverb IR",
        }
    }
    pub(crate) fn node_id(self) -> &'static str {
        match self {
            Self::Cabinet => "__toanwood_cabinet_ir__",
            Self::Reverb => "__toanwood_reverb_ir__",
        }
    }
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
        Self::read(&name, "Local NAM capture".into(), File::open(path)?)
    }

    pub fn read(name: &str, description: String, reader: impl Read) -> Result<Self> {
        let bytes = read_capture(reader)?;
        let prepared = PreparedNam::parse(&bytes)?;
        let kind = prepared.validate_import()?;
        Ok(Self {
            name: name.to_owned(),
            description,
            bytes: bytes.into(),
            prepared,
            kind,
        })
    }
}

#[derive(Clone)]
struct CaptureResource {
    bytes: Arc<[u8]>,
    prepared: Arc<OnceLock<std::result::Result<PreparedNam, String>>>,
    kind: NamKind,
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
        let mut library = Self::workspace();
        let name = "Starter Overdrive";
        let capture = NamImport::read(
            name,
            "Medium-gain overdrive into a vintage tube combo with its cabinet.".into(),
            &include_bytes!("../assets/starter-overdrive.nam")[..],
        )?;
        let amp = "starter-amp";
        let preset = &mut library.presets[0];
        preset.name.clone_from(&capture.name);
        preset.description.clone_from(&capture.description);
        preset.graph = SignalGraph::chain([Node::new(amp, "nam", name, &[])]);
        library.set_node_capture(0, 0, amp, Some(CaptureImport::Nam(capture)), None, false)?;
        Ok(library)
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

    pub fn factory() -> Result<Self> {
        let preset = |id: &str, name: &str, description: &str, effects| Preset {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            scenes: Vec::new(),
            graph: Self::rig_graph(effects),
        };
        let clean = || {
            [
                Node::new(
                    "low-cut",
                    "filter_cut",
                    "Low cut",
                    &[("highPass", 1.0), ("hz", 55.0)],
                ),
                Node::new(
                    "compressor",
                    "compressor_vca",
                    "Light compression",
                    &[("threshold", -18.0), ("ratio", 2.0), ("makeup", 2.0)],
                ),
            ]
        };
        let presets = vec![
            preset(
                "dry",
                "Dry",
                "Direct input. Add a cabinet or reverb IR to build a rig.",
                vec![],
            ),
            preset(
                "clean",
                "Clean",
                "Light compression with a low cut.",
                clean().into(),
            ),
            preset(
                "crunch",
                "Crunch",
                "Soft clipping with a rounded top end.",
                vec![
                    Node::new(
                        "low-cut",
                        "filter_cut",
                        "Low cut",
                        &[("highPass", 1.0), ("hz", 90.0)],
                    ),
                    Node::new(
                        "drive",
                        "soft_clip",
                        "Soft clip",
                        &[("driveDb", 15.0), ("gainDb", -7.0)],
                    ),
                    Node::new("high-cut", "filter_cut", "High cut", &[("hz", 6200.0)]),
                ],
            ),
            preset(
                "room",
                "Room",
                "Clean input with a short room reverb.",
                clean()
                    .into_iter()
                    .chain([Node::new(
                        STOCK_ROOM,
                        "reverb_room",
                        "Room reverb",
                        &[("mix", 0.18), ("decay", 0.38)],
                    )])
                    .collect(),
            ),
        ];
        Ok(Self {
            presets,
            ..Self::empty()
        })
    }

    pub fn remove_factory_defaults(&mut self, selected: usize) -> Option<usize> {
        let stock = Self::factory().expect("factory presets");
        let mut selected_index = None;
        let mut index = 0;
        let mut kept = 0;
        self.presets.retain_mut(|preset| {
            let default = stock.presets.iter().find(|p| p.id == preset.id);
            let keep = match default {
                Some(original) if preset.name == original.name && preset.scenes.is_empty() => {
                    if preset.graph == original.graph {
                        false
                    } else {
                        preset.name = format!("{} rig", original.name);
                        true
                    }
                }
                _ => true,
            };
            if keep {
                if selected == index {
                    selected_index = Some(kept);
                }
                kept += 1;
            }
            index += 1;
            keep
        });
        if self.presets.is_empty() {
            self.new_rig();
        }
        selected_index
    }

    fn rig_graph(effects: Vec<Node>) -> SignalGraph {
        let (room, mut amp): (Vec<_>, Vec<_>) =
            effects.into_iter().partition(|node| node.id == STOCK_ROOM);
        for node in &mut amp {
            node.id.insert_str(0, STOCK_AMP);
        }
        SignalGraph::chain(
            std::iter::once(Node::new(RigSlot::Pedal.node_id(), "gain", "Pedal", &[]))
                .chain(amp)
                .chain(std::iter::once(Node::new(
                    RigSlot::Amp.node_id(),
                    "gain",
                    "Amp",
                    &[],
                )))
                .chain(room),
        )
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
                description: String::new(),
                scenes: Vec::new(),
                graph: SignalGraph::chain([]),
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
        let mut resources = HashMap::new();
        for node in std::iter::once(&mut copy.graph)
            .chain(copy.scenes.iter_mut().map(|scene| &mut scene.graph))
            .flat_map(|graph| &mut graph.nodes)
        {
            for reference in &mut node.resources {
                let resource = self
                    .resources
                    .get(&reference.id)
                    .ok_or("Missing rig capture")?
                    .clone();
                // Each slot owns its capture settings while the file bytes can be shared.
                reference.id = self.capture_id();
                resources.insert(reference.id.clone(), resource);
            }
        }
        let index = self.presets.len();
        self.resources.extend(resources);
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
        let mut files: HashMap<*const u8, String> = HashMap::new();
        let mut resources = Vec::with_capacity(self.resources.len());
        for (id, resource) in &self.resources {
            let key = Arc::as_ptr(&resource.bytes).cast::<u8>();
            let index = files.len();
            let file_name = match files.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.get().clone(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let file_name = format!("{index}.bin");
                    archive.start_file(format!("resources/{file_name}"), options)?;
                    archive.write_all(&resource.bytes)?;
                    entry.insert(file_name.clone());
                    file_name
                }
            };
            resources.push(Resource {
                id: id.clone(),
                file_name,
                kind: resource.kind,
                source: resource.source.clone(),
            });
        }
        archive.start_file("presets.json", options)?;
        serde_json::to_writer(
            &mut archive,
            &WorkspaceManifest {
                presets: &self.presets,
                resources,
            },
        )?;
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
        let manifest: Manifest = serde_json::from_slice(&read_entry(archive, "presets.json")?)?;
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
                    kind: if workspace {
                        resource.kind
                    } else {
                        NamKind::Unknown
                    },
                    source: if workspace { resource.source } else { None },
                },
            );
        }
        if !workspace
            && manifest
                .presets
                .iter()
                .flat_map(|preset| {
                    std::iter::once(&preset.graph)
                        .chain(preset.scenes.iter().map(|scene| &scene.graph))
                })
                .flat_map(|graph| &graph.nodes)
                .any(|node| {
                    node.id == STOCK_ROOM
                        || node.id.starts_with(STOCK_AMP)
                        || RigSlot::ALL.iter().any(|slot| node.id == slot.node_id())
                })
        {
            return Err("Preset archive contains a reserved rig slot ID".into());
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

    pub fn add_nam(&mut self, import: NamImport) -> Result<usize> {
        let index = self.new_rig();
        self.presets[index].graph = Self::rig_graph(Vec::new());
        self.presets[index].name.clone_from(&import.name);
        self.presets[index]
            .description
            .clone_from(&import.description);
        let slot = if import.kind == NamKind::Pedal {
            RigSlot::Pedal
        } else {
            RigSlot::Amp
        };
        self.set_nam(index, 0, slot, import)?;
        Ok(index)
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

    fn prune_captures(&mut self) {
        let used: std::collections::HashSet<_> = self
            .presets
            .iter()
            .flat_map(|p| std::iter::once(&p.graph).chain(p.scenes.iter().map(|s| &s.graph)))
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
        capture: Option<CaptureImport>,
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
            && matches!(&capture, Some(CaptureImport::Nam(model)) if model.prepared.is_slimmable());
        let resource = match capture {
            Some(CaptureImport::Nam(model)) if slot.ir().is_none() => Some((
                model.name,
                CaptureResource {
                    bytes: model.bytes,
                    prepared: Arc::new(OnceLock::from(Ok(model.prepared))),
                    kind: model.kind,
                    source,
                },
            )),
            Some(CaptureImport::Ir(ir)) if slot.ir() == Some(ir.kind) => Some((
                ir.name,
                CaptureResource {
                    bytes: ir.bytes,
                    prepared: Arc::default(),
                    kind: NamKind::Unknown,
                    source,
                },
            )),
            Some(_) => return Err("The capture does not match this effect".into()),
            None => None,
        };
        let id = self.capture_id();
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == target)
            .expect("capture effect checked");
        if !keep_size {
            node.params.remove(NAM_SIZE_PARAM);
        }
        node.resources.clear();
        if let Some((name, resource)) = resource {
            node.label = name;
            node.resources.push(ResourceRef { id: id.clone() });
            self.resources.insert(id, resource);
        }
        self.prune_captures();
        self.graph_changed(preset, scene);
        Ok(())
    }

    fn slot_node(&self, preset: usize, scene: usize, slot: RigSlot) -> Option<&Node> {
        self.graph(preset, scene)
            .ok()?
            .nodes
            .iter()
            .find(|node| node.id == slot.node_id())
    }

    pub fn nam_at(&self, preset: usize, scene: usize, slot: RigSlot) -> Option<(&str, NamKind)> {
        let node = self
            .slot_node(preset, scene, slot)
            .filter(|node| node.kind == "nam")?;
        let resource = self.resources.get(&node.resources.first()?.id)?;
        Some((&node.label, resource.kind))
    }

    pub fn nam_size(&self, preset: usize, scene: usize, slot: RigSlot) -> Option<NamSize> {
        let node = self
            .slot_node(preset, scene, slot)
            .filter(|node| node.kind == "nam")?;
        let prepared = self.prepared_nam(&node.resources.first()?.id).ok()?;
        prepared.is_slimmable().then(|| NamSize::from_node(node))
    }

    pub fn set_nam_size(
        &mut self,
        preset: usize,
        scene: usize,
        slot: RigSlot,
        size: NamSize,
    ) -> Result<()> {
        let current = self
            .nam_size(preset, scene, slot)
            .ok_or("This capture has a fixed NAM size")?;
        if current == size {
            return Ok(());
        }
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == slot.node_id())
            .ok_or("No NAM capture is loaded in this slot")?;
        match size {
            NamSize::Full => {
                node.params.remove(NAM_SIZE_PARAM);
            }
            NamSize::Lite => {
                node.params.insert(NAM_SIZE_PARAM.into(), 0.0);
            }
        }
        self.refresh_rig(preset, scene)
    }

    pub fn set_nam(
        &mut self,
        preset: usize,
        scene: usize,
        slot: RigSlot,
        import: NamImport,
    ) -> Result<()> {
        if slot.ir().is_some() {
            return Err("Choose the pedal or amp slot for a NAM capture".into());
        }
        match (slot, import.kind) {
            (RigSlot::Amp, NamKind::Pedal) => {
                return Err("This capture is a pedal. Load it in the Pedal slot.".into());
            }
            (RigSlot::Pedal, NamKind::Head | NamKind::AmpAndCab) => {
                return Err("This capture belongs in the Amp slot.".into());
            }
            _ => {}
        }
        let id = self.capture_id();
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == slot.node_id())
            .ok_or("Choose a standard rig to load a NAM capture")?;
        node.kind = "nam".into();
        node.label = import.name;
        node.params.remove(NAM_SIZE_PARAM);
        let previous = std::mem::replace(&mut node.resources, vec![ResourceRef { id: id.clone() }]);
        if let Some(previous) = previous.first() {
            self.resources.remove(&previous.id);
        }
        self.resources.insert(
            id,
            CaptureResource {
                bytes: import.bytes,
                prepared: Arc::new(OnceLock::from(Ok(import.prepared))),
                kind: import.kind,
                source: None,
            },
        );
        self.refresh_rig(preset, scene)
    }

    pub fn clear_nam(&mut self, preset: usize, scene: usize, slot: RigSlot) -> Result<()> {
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == slot.node_id() && node.kind == "nam")
            .ok_or("No NAM capture is loaded in this slot")?;
        node.kind = "gain".into();
        node.label = slot.label().into();
        node.params.remove(NAM_SIZE_PARAM);
        if let Some(previous) = node.resources.pop() {
            self.resources.remove(&previous.id);
        }
        self.refresh_rig(preset, scene)
    }

    pub fn set_amp_kind(&mut self, preset: usize, scene: usize, kind: NamKind) -> Result<()> {
        if kind == NamKind::Pedal {
            return Err("A pedal belongs in the Pedal slot".into());
        }
        let resource = self
            .slot_node(preset, scene, RigSlot::Amp)
            .and_then(|node| node.resources.first())
            .ok_or("No amp capture is loaded")?
            .id
            .clone();
        self.resources
            .get_mut(&resource)
            .ok_or("Missing amp capture")?
            .kind = kind;
        self.refresh_rig(preset, scene)
    }

    fn refresh_rig(&mut self, preset: usize, scene: usize) -> Result<()> {
        let amp = self
            .nam_at(preset, scene, RigSlot::Amp)
            .map(|(_, kind)| kind);
        let replace_room = self.ir_name(preset, scene, IrKind::Reverb).is_some();
        for node in &mut self.graph_mut(preset, scene)?.nodes {
            if node.id == IrKind::Cabinet.node_id() {
                node.enabled = amp != Some(NamKind::AmpAndCab);
            } else if node.id == STOCK_ROOM {
                node.enabled = !replace_room;
            } else if node.id.starts_with(STOCK_AMP) {
                node.enabled = amp.is_none();
            }
        }
        *self.revisions.entry((preset, scene)).or_default() += 1;
        self.edit_revision += 1;
        Ok(())
    }

    pub fn ir_name(&self, preset: usize, scene: usize, kind: IrKind) -> Option<&str> {
        self.ir_node(preset, scene, kind)
            .map(|node| node.label.as_str())
    }

    fn ir_node(&self, preset: usize, scene: usize, kind: IrKind) -> Option<&Node> {
        self.graph(preset, scene)
            .ok()?
            .nodes
            .iter()
            .find(|node| node.id == kind.node_id())
    }

    pub fn reverb_mix(&self, preset: usize, scene: usize) -> Option<f32> {
        self.ir_node(preset, scene, IrKind::Reverb)
            .map(|node| node.p("mix", 0.22))
    }

    pub fn set_reverb_mix(&mut self, preset: usize, scene: usize, mix: f32) -> Result<()> {
        if !mix.is_finite() {
            return Err("Reverb mix must be finite".into());
        }
        let node = self
            .graph_mut(preset, scene)?
            .nodes
            .iter_mut()
            .find(|node| node.id == IrKind::Reverb.node_id())
            .ok_or("No reverb IR is loaded")?;
        let mix = mix.clamp(0.0, 1.0);
        if node.p("mix", 0.22) != mix {
            node.params.insert("mix".into(), mix);
            *self.revisions.entry((preset, scene)).or_default() += 1;
            self.edit_revision += 1;
        }
        Ok(())
    }

    pub fn set_ir(&mut self, preset: usize, scene: usize, import: IrImport) -> Result<()> {
        let id = self.capture_id();
        let graph = self.graph_mut(preset, scene)?;
        let kind = import.kind;
        let resource = ResourceRef { id: id.clone() };
        let previous = if let Some(node) = graph
            .nodes
            .iter_mut()
            .find(|node| node.id == kind.node_id())
        {
            node.label = import.name;
            std::mem::replace(&mut node.resources, vec![resource])
                .pop()
                .map(|old| old.id)
        } else {
            let target = if kind == IrKind::Cabinet
                && graph.nodes.iter().any(|node| node.id == STOCK_ROOM)
            {
                STOCK_ROOM
            } else if kind == IrKind::Cabinet
                && graph
                    .nodes
                    .iter()
                    .any(|node| node.id == IrKind::Reverb.node_id())
            {
                IrKind::Reverb.node_id()
            } else {
                "__output__"
            };
            for edge in graph.edges.iter_mut().filter(|edge| edge.to == target) {
                edge.to = kind.node_id().into();
            }
            graph.edges.push(Edge::connect(kind.node_id(), target));
            let mix = if kind == IrKind::Cabinet { 1.0 } else { 0.22 };
            let mut node = Node::new(kind.node_id(), kind.effect(), &import.name, &[("mix", mix)]);
            node.resources.push(resource);
            graph.nodes.push(node);
            None
        };
        if let Some(previous) = previous {
            self.resources.remove(&previous);
        }
        self.resources.insert(
            id,
            CaptureResource {
                bytes: import.bytes,
                prepared: Arc::default(),
                kind: NamKind::Unknown,
                source: None,
            },
        );
        self.refresh_rig(preset, scene)
    }

    pub fn clear_ir(&mut self, preset: usize, scene: usize, kind: IrKind) -> Result<()> {
        let graph = self.graph_mut(preset, scene)?;
        let Some(index) = graph
            .nodes
            .iter()
            .position(|node| node.id == kind.node_id())
        else {
            return Ok(());
        };
        let departure = graph
            .edges
            .iter()
            .position(|edge| edge.from == kind.node_id())
            .ok_or("IR slot is missing its output connection")?;
        let target = graph.edges.remove(departure).to;
        for edge in graph
            .edges
            .iter_mut()
            .filter(|edge| edge.to == kind.node_id())
        {
            edge.to.clone_from(&target);
        }
        let node = graph.nodes.remove(index);
        self.resources.remove(&node.resources[0].id);
        self.refresh_rig(preset, scene)
    }

    pub fn resource(&self, id: &str) -> Result<&[u8]> {
        self.resources
            .get(id)
            .map(|resource| resource.bytes.as_ref())
            .ok_or_else(|| format!("missing embedded resource {id}").into())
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
        let library = Library::factory().unwrap();
        let mut graph = crate::graph::Graph::new(&signal, &library).unwrap();
        let input = [[0.4, 0.6]; crate::BLOCK];
        let mut output = [[0.0; 2]; crate::BLOCK];
        graph.process(&input, &mut output);
        assert_eq!(output, [[0.2, 0.3]; crate::BLOCK]);
    }

    #[test]
    fn live_reverb_mix_keeps_the_impulse_history() {
        let mut library = Library::factory().unwrap();
        let preset = library.find("Dry").unwrap();
        let mut taps = [[0.0; 2]; 2 * crate::BLOCK + 1];
        taps[2 * crate::BLOCK] = [1.0; 2];
        let bytes = impulse(48000, &taps);
        library
            .set_ir(
                preset,
                0,
                IrImport::read("Tail", IrKind::Reverb, bytes.as_slice()).unwrap(),
            )
            .unwrap();
        let mut graph =
            crate::graph::Graph::new(library.graph(preset, 0).unwrap(), &library).unwrap();
        let mut input = [0.0; crate::BLOCK];
        let mut output = [[0.0; 2]; crate::BLOCK];
        input[0] = 1.0;
        graph.process_mono(&input, &mut output);
        graph.set_reverb_mix(0.8);
        input.fill(0.0);
        graph.process_mono(&input, &mut output);
        graph.process_mono(&input, &mut output);
        assert!(output[0][0] > 0.45);
    }

    #[test]
    fn archive_and_standalone_nam_use_the_same_budget() {
        let bytes = br#"{"version":"0.5.4","architecture":"WaveNet","config":{"layers":[
          {"input_size":1,"condition_size":1,"channels":2,"head_size":1,"kernel_size":3,
          "dilations":[100000],"activation":"Tanh","gated":false,"head_bias":true}
        ],"head_scale":1.0},"weights":[1.0]}"#;
        let expected = NamImport::read("Over budget", String::new(), bytes.as_slice())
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
        let mut library = Library::factory().unwrap();
        let file = &include_bytes!("../tests/data/test-model.nam")[..];
        let import = NamImport::read("Imported test model", String::new(), file).unwrap();
        let index = library.add_nam(import).unwrap();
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
        assert!(NamImport::read("Invalid", String::new(), &b"bad model"[..]).is_err());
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
        let mut library = Library::factory().unwrap();
        let original = library.find("Clean").unwrap();
        let mut model = NamImport::read(
            "Head",
            String::new(),
            &include_bytes!("../tests/data/test-model.nam")[..],
        )
        .unwrap();
        model.kind = NamKind::Head;
        library.set_nam(original, 0, RigSlot::Amp, model).unwrap();
        let ir = impulse(48000, &[[0.3; 2], [0.1, -0.1]]);
        for (name, kind) in [("Cab", IrKind::Cabinet), ("Room IR", IrKind::Reverb)] {
            library
                .set_ir(
                    original,
                    0,
                    IrImport::read(name, kind, ir.as_slice()).unwrap(),
                )
                .unwrap();
        }
        library.set_reverb_mix(original, 0, 0.37).unwrap();

        let copy = library.copy_rig(original).unwrap();
        assert_eq!(library.presets[copy].name, "Clean copy");
        let revision = library.revision(copy, 0);
        library.rename_rig(copy, "  Night rig  ").unwrap();
        assert_eq!(library.revision(copy, 0), revision);
        assert!(library.rename_rig(copy, "clean").is_err());
        library.set_amp_kind(copy, 0, NamKind::AmpAndCab).unwrap();
        assert!(
            library
                .slot_node(original, 0, RigSlot::Cabinet)
                .unwrap()
                .enabled
        );
        assert!(
            !library
                .slot_node(copy, 0, RigSlot::Cabinet)
                .unwrap()
                .enabled
        );

        let mut workspace = Cursor::new(Vec::new());
        library.write_workspace(&mut workspace, &copy).unwrap();
        workspace.set_position(0);
        let (mut reopened, selection): (Library, usize) =
            Library::read_workspace(workspace).unwrap();
        assert_eq!(selection, copy);
        assert_eq!(reopened.find("Night rig").unwrap(), copy);
        assert_eq!(
            reopened.nam_at(copy, 0, RigSlot::Amp),
            Some(("Head", NamKind::AmpAndCab))
        );
        assert_eq!(reopened.reverb_mix(copy, 0), Some(0.37));
        reopened.clear_ir(copy, 0, IrKind::Cabinet).unwrap();
        reopened.clear_nam(copy, 0, RigSlot::Amp).unwrap();
        assert_eq!(
            reopened.nam_at(original, 0, RigSlot::Amp),
            Some(("Head", NamKind::Head))
        );
        assert_eq!(reopened.ir_name(original, 0, IrKind::Cabinet), Some("Cab"));
        assert!(crate::graph::Graph::new(reopened.graph(original, 0).unwrap(), &reopened).is_ok());
    }

    #[test]
    fn imported_irs_attach_in_signal_order_and_can_be_replaced_or_removed() {
        use crate::{BLOCK, graph::Graph};

        let mut library = Library::factory().unwrap();
        let nam = NamImport::read(
            "Head",
            String::new(),
            &include_bytes!("../tests/data/test-model.nam")[..],
        )
        .unwrap();
        let index = library.add_nam(nam).unwrap();
        let cab = impulse(48_000, &[[0.0; 2], [0.5; 2], [0.25, -0.25]]);
        let reverb = impulse(44_100, &[[0.0; 2], [0.0; 2], [0.25, -0.25], [0.125; 2]]);
        let mount = |library: &mut Library, name, kind, bytes: &[u8]| {
            library
                .set_ir(index, 0, IrImport::read(name, kind, bytes).unwrap())
                .unwrap();
        };

        mount(&mut library, "Room", IrKind::Reverb, &reverb);
        mount(&mut library, "Cab", IrKind::Cabinet, &cab);
        let graph = library.graph(index, 0).unwrap();
        assert!(graph.edges.iter().any(
            |edge| edge.from == RigSlot::Amp.node_id() && edge.to == IrKind::Cabinet.node_id()
        ));
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == IrKind::Cabinet.node_id()
                    && edge.to == IrKind::Reverb.node_id())
        );
        let mut graph = Graph::new(graph, &library).unwrap();
        let mut dry_graph = Graph::new(library.graph(0, 0).unwrap(), &library).unwrap();
        let input = std::array::from_fn(|i| [if i == 0 { 0.1 } else { 0.0 }; 2]);
        let mut wet = [[0.0; 2]; BLOCK];
        let mut dry = [[0.0; 2]; BLOCK];
        assert_eq!(
            crate::allocation_test::measure(|| graph.process(&input, &mut wet)),
            0
        );
        dry_graph.process(&input, &mut dry);
        assert_eq!(input, dry);
        assert!(wet.iter().flatten().all(|x| x.is_finite()));
        assert_ne!(wet, dry);
        assert!(wet.iter().any(|frame| (frame[0] - frame[1]).abs() > 0.001));

        mount(&mut library, "New Cab", IrKind::Cabinet, &cab);
        assert_eq!(library.ir_name(index, 0, IrKind::Cabinet), Some("New Cab"));
        assert_eq!(library.resources.len(), 3);
        library.clear_ir(index, 0, IrKind::Cabinet).unwrap();
        let graph = library.graph(index, 0).unwrap();
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == RigSlot::Amp.node_id()
                    && edge.to == IrKind::Reverb.node_id())
        );
        assert_eq!(library.ir_name(index, 0, IrKind::Reverb), Some("Room"));
        assert_eq!(library.ir_name(index, 0, IrKind::Cabinet), None);
        assert_eq!(library.revision(index, 0), 5);
        assert_eq!(library.revision(0, 0), 0);
        assert_eq!(library.reverb_mix(index, 0), Some(0.22));
        library.set_reverb_mix(index, 0, 0.35).unwrap();
        assert_eq!(library.reverb_mix(index, 0), Some(0.35));
        assert_eq!(library.revision(index, 0), 6);
        assert!(
            IrImport::read(
                "Silent",
                IrKind::Cabinet,
                impulse(48_000, &[[0.0; 2]]).as_slice()
            )
            .is_err()
        );
    }

    #[test]
    fn swapping_amp_type_keeps_the_cabinet_and_the_rest_of_the_rig() {
        let mut library = Library::factory().unwrap();
        let rig = library.find("Room").unwrap();
        let capture = |name, gear| {
            let mut model: serde_json::Value =
                serde_json::from_slice(include_bytes!("../tests/data/test-model.nam")).unwrap();
            model["metadata"] = serde_json::json!({ "gear_type": gear });
            NamImport::read(name, String::new(), model.to_string().as_bytes()).unwrap()
        };
        let pedal = capture("Pedal capture", "pedal");
        assert_eq!(pedal.kind, NamKind::Pedal);
        library.set_nam(rig, 0, RigSlot::Pedal, pedal).unwrap();
        let cabinet = impulse(48_000, &[[0.5; 2], [0.1; 2]]);
        library
            .set_ir(
                rig,
                0,
                IrImport::read("Cabinet", IrKind::Cabinet, cabinet.as_slice()).unwrap(),
            )
            .unwrap();
        let full = capture("Full rig", "amp_cab");
        assert_eq!(full.kind, NamKind::AmpAndCab);
        library.set_nam(rig, 0, RigSlot::Amp, full).unwrap();
        assert!(!library.slot_node(rig, 0, RigSlot::Cabinet).unwrap().enabled);
        assert_eq!(library.ir_name(rig, 0, IrKind::Cabinet), Some("Cabinet"));
        assert!(
            !library
                .graph(rig, 0)
                .unwrap()
                .nodes
                .iter()
                .any(|node| node.id.starts_with(STOCK_AMP) && node.enabled)
        );

        let head = capture("Head capture", "amp");
        assert_eq!(head.kind, NamKind::Head);
        library.set_nam(rig, 0, RigSlot::Amp, head).unwrap();
        assert!(library.slot_node(rig, 0, RigSlot::Cabinet).unwrap().enabled);
        assert_eq!(
            library.nam_at(rig, 0, RigSlot::Pedal),
            Some(("Pedal capture", NamKind::Pedal))
        );
        let graph = library.graph(rig, 0).unwrap();
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.from == RigSlot::Cabinet.node_id() && edge.to == STOCK_ROOM)
        );

        library.clear_nam(rig, 0, RigSlot::Amp).unwrap();
        assert!(
            library
                .graph(rig, 0)
                .unwrap()
                .nodes
                .iter()
                .any(|node| node.id.starts_with(STOCK_AMP) && node.enabled)
        );
    }
}
