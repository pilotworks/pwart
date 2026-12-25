//! Turns a `Picture` into instanced draws. Pure CPU code, testable without a GPU.

use std::{collections::HashMap, ops::Range};

use bytemuck::{Pod, Zeroable};
use pwart_core::{
    Affine, BlendMode, ColorRange, ColorSpace, GlyphRun, Image, LayerPaint, Op, Paint, Path,
    Picture, Point, RRect, RRectId, Rect, Sampling, Shader, Stroke, StrokeId, Style, TileMode,
};

use pwart_raster::{
    DeviceFilter, GlyphPlacement, PlacedLayer, ShrinkFactors, device_filters, image_alpha,
    layer_region, place_glyphs, shrink_factors, shrunk_paint,
};

use crate::{
    Error,
    bounds::{Placement, RunBounds, op_bounds},
    filters::{Edge, FilterPass, device_rect, pixel_rect, plan_filters, trimmed},
    images::{fits_atlas, small_image_cache},
    layers::texture_size,
    masks::{MaskCache, PlacedMask},
    slots::{Content, SlotCache},
};

/// How many batches a command may look back through. Keeps planning linear.
const MAX_LOOKBACK: usize = 32;

/// Stands for "no shape" or "no clip" in the ids below.
const NONE: u32 = u32::MAX;

/// Marks a shape id as an index into `masks` instead of `rrects`.
const MASK_BIT: u32 = 1 << 31;

/// The same for `shadows`.
const SHADOW_BIT: u32 = 1 << 30;

// The structs below mirror `shape.wgsl`.

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuTransform {
    pub matrix: [f32; 4],
    pub inverse: [f32; 4],
    pub translation: [f32; 2],
    pub units_per_pixel: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuRRect {
    pub rect: [f32; 4],
    pub radii_x: [f32; 4],
    pub radii_y: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuClip {
    pub inverse: [f32; 4],
    pub translation: [f32; 2],
    pub units_per_pixel: [f32; 2],
    pub shape_id: u32,
    pub parent_id: u32,
    /// WGSL rounds the size up to a multiple of 16.
    pub padding: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuMask {
    /// x, y, width, height
    pub device: [i32; 4],
    pub atlas: [i32; 2],
    pub page: u32,
    pub padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuShadow {
    pub caster_id: u32,
    pub box_id: u32,
    pub sigma_local: f32,
    pub is_inset: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuPaint {
    pub color: [f32; 4],
    pub matrix: [f32; 4],
    pub origin: [f32; 2],
    pub kind: u32,
    pub sampling: u32,
    pub source: [i32; 4],
    pub tile: [u32; 2],
    pub first_stop: u32,
    pub stop_count: u32,
    pub atlas: [i32; 2],
    pub page: i32,
    pub blend: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuStop {
    pub color: [f32; 4],
    pub offset: f32,
    pub padding: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Instance {
    /// Not used by masks.
    pub rect_local: [f32; 4],
    /// Intersection of all axis-aligned clips, in device pixels.
    pub clip_device: [f32; 4],
    pub transform_id: u32,
    pub paint_id: u32,
    /// Innermost of the other clips, or `NONE`.
    pub clip_id: u32,
    /// `NONE` for plain rects.
    pub outer_id: u32,
    /// The hole, or `NONE`.
    pub inner_id: u32,
}

/// How a batch gets onto the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchBlend {
    /// By the hardware. See `BlendMode::fades_with_source`.
    Fixed(BlendMode),
    /// By the shader, which needs a copy of the target taken right before. Each
    /// instance has a mode of its own, and none of them may overlap: they could
    /// not see each other.
    Backdrop,
}

impl From<BlendMode> for BatchBlend {
    fn from(mode: BlendMode) -> Self {
        if mode.fades_with_source() {
            Self::Fixed(mode)
        } else {
            Self::Backdrop
        }
    }
}

/// A texture bound for a whole batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchTexture {
    /// Index into `Plan::images`.
    Image(u32),
    /// Id of a layer.
    Layer(u32),
    /// Index into `Plan::backdrops`.
    Backdrop(u32),
}

/// Part of a target that is filtered in the middle of drawing, when the batch that
/// uses it comes up.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BackdropPlan {
    /// Whole device pixels.
    pub area: Rect,
    /// Indices into `Plan::filter_passes`.
    pub filters: Range<usize>,
}

/// Instances drawn with a single draw call.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Batch {
    pub blend: BatchBlend,
    /// Whether it needs the pipelines for rare kinds of paints: programs, layers in space,
    /// gradients between two circles, and images in other color spaces. In the usual shader, they would slow down
    /// everything else, even if they are not used.
    pub is_special: bool,
    /// Batches without a texture accept commands with any texture.
    pub texture: Option<BatchTexture>,
    pub instances: Range<u32>,
    /// Union of the bounds of all its instances, in device pixels.
    pub bounds: Rect,
}

/// Something to draw into: a layer, or in the end the target. A layer with too many
/// others inside is drawn in several parts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerPlan {
    /// Parts of the same layer share this. That of the last plan is the target.
    pub id: u32,
    /// Whole device pixels. The texture begins at its top left corner.
    pub region: Rect,
    /// Indices into `Plan::batches`, in drawing order.
    pub batches: Vec<u32>,
    /// Ids of layers that are read while drawing this part, and not needed
    /// afterwards.
    pub children: Vec<u32>,
    /// Indices into `Plan::filter_passes`, to be applied to the finished layer.
    pub filters: Range<usize>,
    pub starts_with: Start,
    pub is_last: bool,
}

/// What is in a layer before its first command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Transparent,
    /// The color or the content the caller asked for.
    Target,
    /// What the parts before have drawn.
    EarlierParts,
}

/// Everything needed to draw one picture. Reused between frames so that its
/// buffers only grow.
#[derive(Default)]
pub(crate) struct Plan {
    pub transforms: Vec<GpuTransform>,
    pub paints: Vec<GpuPaint>,
    pub stops: Vec<GpuStop>,
    pub rrects: Vec<GpuRRect>,
    /// For each rrect of the picture, its index in `rrects`, or `NONE`.
    rrect_ids: Vec<u32>,
    pub clips: Vec<GpuClip>,
    /// For each clip, device rects in which it lets everything through.
    clip_insides: Vec<[Rect; 2]>,
    pub masks: Vec<GpuMask>,
    pub shadows: Vec<GpuShadow>,
    pub filter_passes: Vec<FilterPass>,
    pub backdrops: Vec<BackdropPlan>,
    /// Images that need a texture of their own. Each one appears once.
    pub images: Vec<Image>,
    /// Grouped by batch.
    pub instances: Vec<Instance>,
    pub batches: Vec<Batch>,
    /// In the order they have to be drawn. The last one is the target itself.
    pub layers: Vec<LayerPlan>,
    /// In drawing order.
    ordered: Vec<Placed>,
    saved: Vec<Saved>,
    /// Layers being drawn at the moment, from the outside in. The first one is the
    /// target.
    open: Vec<OpenLayer>,
    /// Number of layers so far. Used for new ids.
    pub layer_count: u32,
    /// Textures that exist at this point of the frame, in bytes. An estimate.
    live_bytes: u64,
    /// Layers and filters that were left out, because they need too much memory.
    pub refused: usize,
    /// Of the target, and therefore of all layers.
    pub range: ColorRange,
    /// What the GPU may still do for this picture.
    pixels_left: f64,
    /// For each clip, how many there are with those around it.
    clip_depths: Vec<u32>,
}

struct Saved {
    state: State,
    /// Set if a layer began here.
    layer: Option<LayerUse>,
}

/// How a layer is put down.
struct LayerUse {
    filters: Vec<DeviceFilter>,
    alpha: f32,
    blend: BlendMode,
    /// Set if it is turned in space.
    placed: Option<PlacedLayer>,
}

struct OpenLayer {
    id: u32,
    /// Whole device pixels. Final once the first part is planned.
    region: Rect,
    /// Pixels that can be seen in the end.
    visible: Rect,
    batches: Vec<u32>,
    children: Vec<u32>,
    /// Textures of all `children`.
    child_bytes: u64,
    /// Its own texture, once that is counted. Always zero for the target.
    own_bytes: u64,
    starts_with: Start,
}

impl OpenLayer {
    fn new(id: u32, region: Rect, visible: Rect) -> Self {
        Self {
            id,
            region,
            visible,
            batches: Vec::new(),
            children: Vec::new(),
            child_bytes: 0,
            own_bytes: 0,
            starts_with: Start::Transparent,
        }
    }

    fn has_parts(&self) -> bool {
        self.starts_with == Start::EarlierParts
    }
}

struct Placed {
    instance: Instance,
    batch: u32,
    #[cfg(test)]
    bounds: Rect,
}

#[derive(Clone, Copy)]
struct State {
    transform: Affine,
    /// Set by the first command that uses `transform`.
    prepared: Option<Prepared>,
    clip_device: Rect,
    clip_id: u32,
    /// Contains every pixel the clips let through.
    clip_bounds: Rect,
}

#[derive(Clone, Copy)]
enum Prepared {
    /// Cannot be drawn with.
    Unusable,
    Ready {
        id: u32,
        units_per_pixel: [f32; 2],
    },
}

impl State {
    /// Without any clips other than the edge of a layer.
    fn new(transform: Affine, region: Rect) -> Self {
        Self {
            transform,
            prepared: None,
            clip_device: region,
            clip_id: NONE,
            clip_bounds: region,
        }
    }

    /// Clips everything away.
    fn hide_all(&mut self) {
        self.clip_device = Rect::default();
        self.clip_bounds = Rect::default();
    }
}

/// What to draw, before transform and clip are applied.
struct Shape {
    rect: Rect,
    outer_id: u32,
    inner_id: u32,
}

/// A path, or a line along it.
#[derive(Clone, Copy)]
struct OutlinePath<'a> {
    path: &'a Path,
    stroke: Option<&'a Stroke>,
    /// Places the path. Colors follow the transform of the state instead.
    to_device: Affine,
}

struct PlacedRun<'a> {
    run: &'a GlyphRun,
    origin: Point,
    /// In em units.
    stroke: Option<Stroke>,
}

/// What a paint means for batching.
#[derive(Clone, Copy)]
struct PaintUse {
    /// Index into `Plan::paints`.
    id: u32,
    blend: BatchBlend,
    /// See `Batch::is_special`.
    is_special: bool,
    /// Number of instructions. Zero for paints without a program.
    program_length: u32,
    texture: Option<BatchTexture>,
}

/// Paints of a picture that are in use.
struct PaintUses {
    plain: Vec<Option<PaintUse>>,
    /// The same paint may need its image in several sizes.
    shrunk: HashMap<(u32, ShrinkFactors), PaintUse>,
}

/// Outlives single frames.
pub(crate) struct Caches {
    pub masks: MaskCache,
    /// Small images by id.
    pub small_images: SlotCache<u64>,
    pub runs: RunBounds,
    /// For all layers of a frame together, in bytes.
    pub max_layer_bytes: u64,
    /// See `RenderLimits::pixels`.
    pub max_pixels: u64,
    max_texture_size: i32,
}

/// Enough for several blurred layers on a 5K screen.
pub(crate) const DEFAULT_LAYER_BYTES: u64 = 1 << 30;

/// Takes about 0.2 seconds on the development machine. Covers a 4K screen 240 times.
pub(crate) const DEFAULT_PIXELS: u64 = 2_000_000_000;

/// How much longer some pixels take than a simple one. Measured, but roughly: this only
/// has to tell a slow frame from one that never ends.
const FILTER_COST: f64 = 6.0;
const BACKDROP_COST: f64 = 3.0;
/// To begin with a program, before any of its instructions. Each of those takes about as
/// long as a simple pixel.
const PROGRAM_COST: f64 = 15.0;

impl Caches {
    pub fn new(max_page_size: u32, max_pages: u32) -> Self {
        Self {
            masks: MaskCache::new(max_page_size, max_pages),
            small_images: small_image_cache(max_page_size, max_pages),
            runs: RunBounds::default(),
            max_layer_bytes: DEFAULT_LAYER_BYTES,
            max_pixels: DEFAULT_PIXELS,
            max_texture_size: max_page_size as i32,
        }
    }

    pub fn begin_frame(&mut self) {
        self.masks.slots.begin_frame();
        self.small_images.begin_frame();
    }
}

impl Plan {
    /// With `merge` off, every command becomes its own batch.
    ///
    /// If `is_readable` is off, the target cannot be copied. A picture that needs
    /// that is drawn into a layer first.
    ///
    /// Fails when everything visible does not fit into the atlases.
    pub fn build(
        &mut self,
        picture: &Picture,
        viewport: Rect,
        caches: &mut Caches,
        merge: bool,
        is_readable: bool,
    ) -> Result<(), Error> {
        self.transforms.clear();
        self.paints.clear();
        self.stops.clear();
        self.rrects.clear();
        self.clips.clear();
        self.clip_insides.clear();
        self.masks.clear();
        self.shadows.clear();
        self.filter_passes.clear();
        self.backdrops.clear();
        self.images.clear();
        self.instances.clear();
        self.batches.clear();
        self.ordered.clear();
        self.layers.clear();
        self.saved.clear();
        self.open.clear();
        self.layer_count = 0;
        self.live_bytes = 0;
        self.refused = 0;
        self.pixels_left = caches.max_pixels as f64;
        self.clip_depths.clear();
        self.open_layer(viewport, viewport);
        self.open[0].starts_with = Start::Target;
        let limits = LayerLimits {
            max_size: caches.max_texture_size,
            max_bytes: caches.max_layer_bytes,
        };

        // Paints and rrects go into the tables when they are first used, if ever.
        let mut uses = PaintUses {
            plain: vec![None; picture.paints().len()],
            shrunk: HashMap::new(),
        };
        self.rrect_ids.clear();
        self.rrect_ids.resize(picture.rrects().len(), NONE);

        let mut state = State::new(Affine::IDENTITY, viewport);
        let mut placement = Placement::new(state.transform);
        let rrect = |id: RRectId| picture.rrects()[id.0 as usize].rect;
        let stroke = |id: Option<StrokeId>| id.map(|id| &picture.strokes()[id.0 as usize]);
        // Counts the open saves inside a layer that cannot be seen.
        let mut hidden_depth = 0;
        // Set when the next command stands for a whole layer.
        let mut folded: Option<&LayerPaint> = None;
        let ops = picture.ops();
        for (index, op) in ops.iter().enumerate() {
            if hidden_depth > 0 {
                match op {
                    Op::Save | Op::SaveLayer { .. } | Op::SaveLayer3d { .. } => hidden_depth += 1,
                    Op::Restore => hidden_depth -= 1,
                    _ => {}
                }
                continue;
            }
            if placement.transform != state.transform {
                placement = Placement::new(state.transform);
            }
            // Before anything else, because most of a long page is not visible.
            if let Some(bounds) = op_bounds(op, picture, &placement, &mut caches.runs)
                && !bounds.intersects(state.clip_bounds)
            {
                continue;
            }
            let (shape, paint) = match *op {
                Op::Save => {
                    self.saved.push(Saved { state, layer: None });
                    continue;
                }
                Op::SaveLayer { bounds, paint } => {
                    let paint = &picture.layers()[paint.0 as usize];
                    if bounds.is_none() && is_single_command(&ops[index + 1..], picture, paint) {
                        folded = Some(paint);
                        self.saved.push(Saved { state, layer: None });
                        continue;
                    }
                    let filters = device_filters(&paint.filters, state.transform, self.range);
                    let region = layer_region(state.clip_bounds, bounds, state.transform, &filters);
                    let changes_nothing = paint.blend == BlendMode::Dst
                        || (paint.alpha == 0.0 && paint.blend.ignores_transparent_source());
                    if region.is_empty() || changes_nothing {
                        hidden_depth = 1;
                        continue;
                    }
                    let layer = Some(LayerUse {
                        filters,
                        alpha: paint.alpha,
                        blend: paint.blend,
                        placed: None,
                    });
                    self.saved.push(Saved { state, layer });
                    self.open_layer(region, state.clip_bounds);
                    // The clips so far apply to the finished layer, not to its content.
                    state = State::new(state.transform, region);
                    continue;
                }
                Op::SaveLayer3d {
                    bounds,
                    matrix,
                    paint,
                } => {
                    let paint = &picture.layers()[paint.0 as usize];
                    let matrix = &picture.matrices()[matrix.0 as usize];
                    let filters = |to_layer| device_filters(&paint.filters, to_layer, self.range);
                    // Room for the margins of blurs.
                    let max = limits.max_size as u32 - 128;
                    let placed = PlacedLayer::new(bounds, matrix, state.transform, filters, max);
                    let visible =
                        placed.filter(|(p, _)| p.bounds_device.intersects(state.clip_bounds));
                    let changes_nothing = paint.blend == BlendMode::Dst || paint.alpha == 0.0;
                    let Some((placed, filters)) = visible.filter(|_| !changes_nothing) else {
                        hidden_depth = 1;
                        continue;
                    };
                    let layer = Some(LayerUse {
                        filters,
                        alpha: paint.alpha,
                        blend: paint.blend,
                        placed: Some(placed),
                    });
                    self.saved.push(Saved { state, layer });
                    let region = device_rect(placed.content);
                    self.open_layer(region, region);
                    state = State::new(placed.to_layer, region);
                    continue;
                }
                Op::Restore => {
                    folded = None;
                    if let Some(saved) = self.saved.pop() {
                        state = saved.state;
                        if let Some(layer) = saved.layer {
                            self.put_down(&state, &layer, false, limits, merge);
                        }
                    }
                    continue;
                }
                Op::FilterBackdrop { shape: id, filters } => {
                    let filters = &picture.filters()[filters.0 as usize];
                    let filters = device_filters(filters, state.transform, self.range);
                    let shape = Shape {
                        rect: rrect(id),
                        outer_id: self.use_rrect(id, picture),
                        inner_id: NONE,
                    };
                    self.filter_backdrop(&mut state, &shape, &filters, limits, merge);
                    continue;
                }
                Op::Concat(inner) => {
                    state.transform = inner.then(state.transform);
                    state.prepared = None;
                    continue;
                }
                Op::ClipRect(rect) => {
                    self.clip(&mut state, rect, None);
                    continue;
                }
                Op::ClipRRect(id) => {
                    self.clip(&mut state, rrect(id), Some((id, picture)));
                    continue;
                }
                Op::ClipPath(id) => {
                    let path = &picture.paths()[id.0 as usize];
                    self.clip_path(&mut state, path, &mut caches.masks)?;
                    continue;
                }
                Op::DrawPath {
                    path,
                    stroke: pen,
                    paint,
                } => {
                    let path = &picture.paths()[path.0 as usize];
                    let mut paint = self.use_paint(paint.0, picture, &state, &mut uses, caches)?;
                    if let Some(layer) = folded.take() {
                        paint = self.fold_into(paint, layer);
                    }
                    let to_device = state.transform;
                    let masks = &mut caches.masks;
                    let line = OutlinePath {
                        path,
                        stroke: stroke(pen),
                        to_device,
                    };
                    self.draw_path(&mut state, line, paint, masks, merge)?;
                    continue;
                }
                Op::DrawGlyphs {
                    run,
                    origin,
                    stroke: pen,
                    paint,
                } => {
                    let run = &picture.glyph_runs()[run.0 as usize];
                    // Glyphs are drawn in em units.
                    let pen = stroke(pen).map(|stroke| stroke.scaled(1.0 / run.size));
                    if pen == Some(None) {
                        continue;
                    }
                    let used = self.use_paint(paint.0, picture, &state, &mut uses, caches)?;
                    let paint = &picture.paints()[paint.0 as usize];
                    let glyphs = PlacedRun {
                        run,
                        origin,
                        stroke: pen.flatten(),
                    };
                    self.draw_glyphs(&mut state, &glyphs, paint, used, caches, merge)?;
                    continue;
                }
                Op::DrawRect { rect, paint } => {
                    let shape = Shape {
                        rect,
                        outer_id: NONE,
                        inner_id: NONE,
                    };
                    (shape, paint)
                }
                Op::DrawRRect { rrect: id, paint } => {
                    let shape = Shape {
                        rect: rrect(id),
                        outer_id: self.use_rrect(id, picture),
                        inner_id: NONE,
                    };
                    (shape, paint)
                }
                Op::DrawDRRect {
                    outer,
                    inner,
                    paint,
                } => {
                    let shape = Shape {
                        rect: rrect(outer),
                        outer_id: self.use_rrect(outer, picture),
                        inner_id: self.use_rrect(inner, picture),
                    };
                    (shape, paint)
                }
                Op::DrawBoxShadow {
                    caster,
                    shape,
                    sigma,
                    is_inset,
                    paint,
                } => {
                    let shadow = GpuShadow {
                        caster_id: self.use_rrect(caster, picture),
                        box_id: self.use_rrect(shape, picture),
                        sigma_local: sigma,
                        is_inset: u32::from(is_inset),
                    };
                    self.shadows.push(shadow);
                    // Farther away, less than half a step of an 8-bit color is left.
                    let reach = 3.0 * sigma;
                    let shape = Shape {
                        rect: if is_inset {
                            rrect(shape)
                        } else {
                            rrect(caster).outset(reach, reach)
                        },
                        outer_id: (self.shadows.len() - 1) as u32 | SHADOW_BIT,
                        inner_id: NONE,
                    };
                    (shape, paint)
                }
                _ => unimplemented!("{op:?}"),
            };
            let mut paint = self.use_paint(paint.0, picture, &state, &mut uses, caches)?;
            if let Some(layer) = folded.take() {
                paint = self.fold_into(paint, layer);
            }
            self.draw(&mut state, &shape, paint, merge);
        }
        let target = self.open[0].id;
        let earlier = self.layers.iter().filter(|part| part.id == target);
        let earlier = earlier.flat_map(|part| &part.batches);
        let mut batches = earlier.chain(&self.open[0].batches);
        let reads_target = batches.any(|i| self.batches[*i as usize].blend == BatchBlend::Backdrop);
        if reads_target && !is_readable {
            self.open_layer(viewport, viewport);
            self.open.rotate_right(1);
            let state = State::new(Affine::IDENTITY, viewport);
            let layer = LayerUse {
                filters: Vec::new(),
                alpha: 1.0,
                blend: BlendMode::SrcOver,
                placed: None,
            };
            self.put_down(&state, &layer, true, limits, merge);
        }
        self.end_part(0, 0..0, true);
        self.open.clear();
        self.group_instances();
        Ok(())
    }

    /// Whether the picture had to be drawn into a layer, because the target
    /// cannot be read.
    pub fn avoids_reading_target(&self) -> bool {
        self.layers
            .last()
            .is_some_and(|l| l.starts_with == Start::Transparent)
    }

    fn open_layer(&mut self, region: Rect, visible: Rect) {
        self.open
            .push(OpenLayer::new(self.layer_count, region, visible));
        self.layer_count += 1;
    }

    /// Plans everything that was added to an open layer since the last part.
    fn end_part(&mut self, depth: usize, filters: Range<usize>, is_last: bool) {
        let layer = &mut self.open[depth];
        self.live_bytes -= layer.child_bytes;
        layer.child_bytes = 0;
        self.layers.push(LayerPlan {
            id: layer.id,
            region: layer.region,
            batches: std::mem::take(&mut layer.batches),
            children: std::mem::take(&mut layer.children),
            filters,
            starts_with: layer.starts_with,
            is_last,
        });
        layer.starts_with = Start::EarlierParts;
    }

    /// Makes sure that textures of `bytes` can exist in addition to those that are
    /// needed at the moment. Returns false if that is impossible.
    ///
    /// All layers with the same parent wait until it is drawn. If they become too
    /// many, the parent is drawn with those so far, and continued later.
    fn make_room(&mut self, bytes: u64, limits: LayerLimits) -> bool {
        while self.live_bytes + bytes > limits.max_bytes {
            let layers = self.open.iter().enumerate();
            let Some((depth, layer)) = layers.max_by_key(|(_, layer)| layer.child_bytes) else {
                return false;
            };
            if layer.child_bytes == 0 {
                return false;
            }
            // The target exists anyway.
            if depth > 0 && !layer.has_parts() {
                let (region, visible) = (pixel_rect(layer.region), pixel_rect(layer.visible));
                let region = device_rect(trimmed(region, visible, limits.max_size));
                self.open[depth].region = region;
                let own = texture_bytes(region);
                if own >= self.open[depth].child_bytes {
                    // Would not help.
                    return false;
                }
                self.open[depth].own_bytes = own;
                self.live_bytes += own;
            }
            self.end_part(depth, 0..0, false);
        }
        true
    }

    /// Finishes the innermost open layer, and draws it into the one around it.
    ///
    /// `state` is the one outside of the layer. `replaces_target` is set for the
    /// layer that stands in for the target.
    fn put_down(
        &mut self,
        state: &State,
        paint: &LayerUse,
        replaces_target: bool,
        limits: LayerLimits,
        merge: bool,
    ) {
        let Some(mut layer) = self.open.pop() else {
            return;
        };
        let max_size = limits.max_size;
        let visible = match &paint.placed {
            Some(placed) => placed.shown,
            None => pixel_rect(state.clip_bounds),
        };
        let fills_transparent = paint.filters.iter().any(DeviceFilter::fills_transparent);
        let is_used_part_enough = paint.blend.ignores_transparent_source() && !fills_transparent;
        if !layer.has_parts() {
            if is_used_part_enough && !replaces_target {
                // Often much smaller than what the clips would allow.
                let used = layer
                    .batches
                    .iter()
                    .map(|i| self.batches[*i as usize].bounds);
                let Some(used) = used.reduce(Rect::union) else {
                    return self.abandon(layer);
                };
                layer.region = layer.region.intersection(used.round_out());
            }
            layer.region = device_rect(trimmed(pixel_rect(layer.region), visible, max_size));
        }
        let region = layer.region;
        let first = self.filter_passes.len();
        let shown = if paint.filters.is_empty() {
            region
        } else {
            device_rect(plan_filters(
                &mut self.filter_passes,
                &paint.filters,
                pixel_rect(region),
                visible,
                Edge::Transparent,
                max_size,
            ))
        };
        let filters = first..self.filter_passes.len();
        let own_bytes = if layer.has_parts() || layer.starts_with == Start::Target {
            0
        } else {
            texture_bytes(region)
        };
        let filter_bytes = self.filter_bytes(filters.clone());
        let cost = pixels(region) + self.filter_cost(filters.clone());
        // Its children are still in use, so room has to be made elsewhere.
        if !self.spend(cost) || !self.make_room(own_bytes + filter_bytes, limits) {
            self.filter_passes.truncate(first);
            self.refused += 1;
            return self.abandon(layer);
        }
        let index = layer.id;
        // What remains of it: the finished layer, or the result of the last filter.
        let result_bytes = match self.filter_passes[filters.clone()].last() {
            Some(pass) => pass_bytes(pass),
            None => texture_bytes(region),
        };
        self.live_bytes -= layer.own_bytes;
        self.open.push(layer);
        self.end_part(self.open.len() - 1, filters, true);
        self.open.pop();
        if let Some(parent) = self.open.last_mut() {
            parent.children.push(index);
            parent.child_bytes += result_bytes;
            self.live_bytes += result_bytes;
        }

        let texture = BatchTexture::Layer(index);
        if let Some(placed) = &paint.placed {
            return self.put_down_3d(state, placed, shown, texture, paint, merge);
        }
        let used = self.layer_paint(shown, texture, paint.alpha, paint.blend);
        let shape = Shape {
            rect: shown,
            outer_id: NONE,
            inner_id: NONE,
        };
        let mut state = State {
            transform: Affine::IDENTITY,
            prepared: None,
            ..*state
        };
        // Whole pixels need no margin for antialiasing.
        if let Some((transform_id, _)) = self.prepare(&mut state) {
            self.add_instance(&state, &shape, transform_id, shown, used, merge);
        }
    }

    /// Leaves out a layer. What was drawn for it already is released together with the
    /// layers around it.
    fn abandon(&mut self, layer: OpenLayer) {
        let Some(parent) = self.open.last_mut() else {
            return;
        };
        parent.child_bytes += layer.child_bytes;
        let has_parts = layer.has_parts();
        parent.children.extend(layer.children);
        if has_parts {
            parent.children.push(layer.id);
            parent.child_bytes += layer.own_bytes;
        }
    }

    /// Memory for running some filters, without their input. Passes give back their
    /// textures early: at most three are in use at the same time.
    fn filter_bytes(&self, passes: Range<usize>) -> u64 {
        let mut bytes: Vec<u64> = self.filter_passes[passes].iter().map(pass_bytes).collect();
        bytes.sort_unstable_by(|a, b| b.cmp(a));
        bytes.iter().take(3).sum()
    }

    fn filter_cost(&self, passes: Range<usize>) -> f64 {
        let sizes = self.filter_passes[passes].iter().map(|pass| pass.size);
        let pixels = sizes.map(|(width, height)| f64::from(width) * f64::from(height));
        pixels.sum::<f64>() * FILTER_COST
    }

    /// Returns false if the GPU has enough to do already. Smaller things may still fit.
    fn spend(&mut self, cost: f64) -> bool {
        let is_possible = cost <= self.pixels_left;
        if is_possible {
            self.pixels_left -= cost;
        }
        is_possible
    }

    /// Draws a finished layer that was turned in space. `region` is the part of it that the
    /// texture has. The rest is transparent.
    fn put_down_3d(
        &mut self,
        state: &State,
        placed: &PlacedLayer,
        region: Rect,
        texture: BatchTexture,
        layer: &LayerUse,
        merge: bool,
    ) {
        let [x, y, w] = placed.from_device;
        let bits = |v: f32| v.to_bits() as i32;
        let (left, top) = (placed.shown.left as f32, placed.shown.top as f32);
        self.paints.push(GpuPaint {
            color: [layer.alpha; 4],
            matrix: [x[0], y[0], x[1], y[1]],
            origin: [x[2], y[2]],
            kind: 7,
            source: [bits(w[0]), bits(w[1]), bits(w[2]), 0],
            tile: [placed.shown.width(), placed.shown.height()],
            atlas: [(region.left - left) as i32, (region.top - top) as i32],
            first_stop: region.width() as u32,
            stop_count: region.height() as u32,
            page: -1,
            blend: layer.blend as u32,
            ..Default::default()
        });
        let paint = PaintUse {
            id: (self.paints.len() - 1) as u32,
            is_special: true,
            program_length: 0,
            blend: layer.blend.into(),
            texture: Some(texture),
        };
        // The shader cuts the exact shape out of this.
        let room = state.clip_bounds.outset(2.0, 2.0).round_out();
        let shape = Shape {
            rect: placed.bounds_device.intersection(room),
            outer_id: NONE,
            inner_id: NONE,
        };
        let mut state = State {
            transform: Affine::IDENTITY,
            prepared: None,
            ..*state
        };
        self.draw(&mut state, &shape, paint, merge);
    }

    /// Paint that shows a texture whose pixels line up with those of the target.
    fn layer_paint(
        &mut self,
        region: Rect,
        texture: BatchTexture,
        alpha: f32,
        blend: BlendMode,
    ) -> PaintUse {
        self.paints.push(GpuPaint {
            color: [alpha; 4],
            origin: [region.left, region.top],
            kind: 5,
            page: -1,
            blend: blend as u32,
            ..Default::default()
        });
        PaintUse {
            id: (self.paints.len() - 1) as u32,
            is_special: false,
            program_length: 0,
            blend: blend.into(),
            texture: Some(texture),
        }
    }

    /// Replaces the inside of a shape by a filtered copy of itself.
    fn filter_backdrop(
        &mut self,
        state: &mut State,
        shape: &Shape,
        filters: &[DeviceFilter],
        limits: LayerLimits,
        merge: bool,
    ) {
        let Some(layer) = self.open.last_mut() else {
            return;
        };
        // Usually, a layer that does not fit into a texture is cut at the end, when it is
        // known which part is empty. But here, its content is needed already.
        let visible = pixel_rect(layer.visible);
        layer.region = device_rect(trimmed(pixel_rect(layer.region), visible, limits.max_size));
        let region = layer.region;
        // The clips do not matter here: what they hide can still be blurred into
        // what they show.
        let area = state.transform.map_rect_bounds(shape.rect);
        let area = area.round_out().intersection(region);
        let Some((transform_id, _)) = self.prepare(state) else {
            return;
        };
        if area.is_empty() || state.clip_bounds.intersection(area).is_empty() {
            return;
        }
        let first = self.filter_passes.len();
        let pixels = pixel_rect(area);
        plan_filters(
            &mut self.filter_passes,
            filters,
            pixels,
            pixels,
            Edge::Mirror,
            limits.max_size,
        );
        if first == self.filter_passes.len() {
            return;
        }
        let bytes = texture_bytes(area) + self.filter_bytes(first..self.filter_passes.len());
        let cost = self.filter_cost(first..self.filter_passes.len());
        if !self.spend(cost) || !self.make_room(bytes, limits) {
            self.filter_passes.truncate(first);
            self.refused += 1;
            return;
        }
        self.backdrops.push(BackdropPlan {
            area,
            filters: first..self.filter_passes.len(),
        });
        let texture = BatchTexture::Backdrop((self.backdrops.len() - 1) as u32);
        let paint = self.layer_paint(area, texture, 1.0, BlendMode::Src);
        // Reads all of it, so nothing in there may be drawn in a different order,
        // even where the clips hide the result.
        // The soft edge of a sharp, slanted corner reaches farther than its bounds.
        // There is nothing in the filtered copy out there.
        let state = State {
            clip_device: state.clip_device.intersection(area),
            ..*state
        };
        let instance = Self::instance(&state, shape, transform_id, paint.id);
        self.push_instance(instance, area, paint, merge);
    }

    /// Paint for the only command of a layer, so that it can be drawn directly.
    fn fold_into(&mut self, paint: PaintUse, layer: &LayerPaint) -> PaintUse {
        let original = self.paints[paint.id as usize];
        self.paints.push(GpuPaint {
            color: original.color.map(|v| v * layer.alpha),
            blend: layer.blend as u32,
            ..original
        });
        PaintUse {
            id: (self.paints.len() - 1) as u32,
            blend: layer.blend.into(),
            ..paint
        }
    }

    fn clip(&mut self, state: &mut State, rect: Rect, rounded: Option<(RRectId, &Picture)>) {
        let Some(inverse) = state.transform.inverse().filter(|_| !rect.is_empty()) else {
            return state.hide_all();
        };
        let units_per_pixel = inverse.row_lengths();
        let [dx, dy] = units_per_pixel;
        // One pixel of margin for antialiasing.
        let bounds = state.transform.map_rect_bounds(rect.outset(dx, dy));
        state.clip_bounds = state.clip_bounds.intersection(bounds);
        if state.clip_bounds.is_empty() {
            return state.hide_all();
        }

        if rounded.is_none() && state.transform.keeps_axis_alignment() {
            let device = state.transform.map_rect_bounds(rect);
            state.clip_device = state.clip_device.intersection(device);
            return;
        }
        let shape_id = match rounded {
            Some((id, picture)) => self.use_rrect(id, picture),
            None => {
                self.rrects.push(gpu_rrect(&RRect::uniform(rect, 0.0)));
                (self.rrects.len() - 1) as u32
            }
        };
        let radii = rounded.map_or_else(Default::default, |(id, picture)| {
            picture.rrects()[id.0 as usize].radii
        });
        self.clip_insides
            .push(uncut_areas(rect, radii, state.transform));
        self.clips.push(GpuClip {
            inverse: [inverse.a, inverse.b, inverse.c, inverse.d],
            translation: [state.transform.e, state.transform.f],
            units_per_pixel,
            shape_id,
            parent_id: state.clip_id,
            padding: [0; 2],
        });
        self.count_clip(state.clip_id);
        state.clip_id = (self.clips.len() - 1) as u32;
    }

    fn clip_path(
        &mut self,
        state: &mut State,
        path: &Path,
        cache: &mut MaskCache,
    ) -> Result<(), Error> {
        let transform = state.transform;
        let is_usable = !state.clip_bounds.is_empty() && transform.inverse().is_some();
        let mask = if is_usable {
            cache.place_whole(path, transform, state.clip_bounds)?
        } else {
            None
        };
        let Some(mask) = mask else {
            state.hide_all();
            return Ok(());
        };
        let (shape_id, bounds) = self.add_mask(mask);
        state.clip_bounds = state.clip_bounds.intersection(bounds);
        self.clip_insides.push([Rect::default(); 2]);
        self.clips.push(GpuClip {
            shape_id,
            parent_id: state.clip_id,
            ..GpuClip::zeroed()
        });
        self.count_clip(state.clip_id);
        state.clip_id = (self.clips.len() - 1) as u32;
        Ok(())
    }

    /// Call after adding a clip.
    fn count_clip(&mut self, parent: u32) {
        let depth = self.clip_depths.get(parent as usize).map_or(0, |d| *d);
        self.clip_depths.push(depth + 1);
    }

    /// Shape id and device bounds of a mask.
    fn add_mask(&mut self, PlacedMask { device, slot }: PlacedMask) -> (u32, Rect) {
        self.masks.push(GpuMask {
            device: [
                device.left,
                device.top,
                device.width() as i32,
                device.height() as i32,
            ],
            atlas: [slot.x as i32, slot.y as i32],
            page: slot.page,
            padding: 0,
        });
        let id = (self.masks.len() - 1) as u32 | MASK_BIT;
        (id, device_rect(device))
    }

    /// Index into `rrects` for one that belongs to the picture.
    fn use_rrect(&mut self, id: RRectId, picture: &Picture) -> u32 {
        let index = &mut self.rrect_ids[id.0 as usize];
        if *index == NONE {
            *index = self.rrects.len() as u32;
            self.rrects
                .push(gpu_rrect(&picture.rrects()[id.0 as usize]));
        }
        *index
    }

    /// Looks up a paint of the picture, placing its image if it has one. How large the
    /// image has to be depends on the transform.
    fn use_paint(
        &mut self,
        id: u32,
        picture: &Picture,
        state: &State,
        uses: &mut PaintUses,
        caches: &mut Caches,
    ) -> Result<PaintUse, Error> {
        let paint = &picture.paints()[id as usize];
        let factors = shrink_factors(paint, state.transform);
        let known = match factors {
            None => uses.plain[id as usize],
            Some(factors) => uses.shrunk.get(&(id, factors)).copied(),
        };
        if let Some(found) = known {
            return Ok(found);
        }
        let found = self.add_paint(paint, factors, caches)?;
        match factors {
            None => uses.plain[id as usize] = Some(found),
            Some(factors) => {
                uses.shrunk.insert((id, factors), found);
            }
        }
        Ok(found)
    }

    /// Adds a paint to the table, with a smaller copy of its image if necessary.
    fn add_paint(
        &mut self,
        paint: &Paint,
        factors: Option<ShrinkFactors>,
        caches: &mut Caches,
    ) -> Result<PaintUse, Error> {
        let shrunk = factors.and_then(|factors| shrunk_paint(paint, factors));
        let paint = shrunk.as_ref().unwrap_or(paint);
        self.paints
            .push(gpu_paint(paint, &mut self.stops, self.range));
        let id = (self.paints.len() - 1) as u32;
        let (image, program_length) = match &paint.shader {
            Shader::Image { image, .. } => (Some(image), 0),
            Shader::Program { program, image, .. } => {
                (image.as_ref(), program.instructions().len() as u32)
            }
            _ => (None, 0),
        };
        let texture = match image {
            Some(image) => self.place_image(id, image, caches)?,
            None => None,
        };
        let is_rare_gradient = matches!(paint.shader, Shader::TwoCircleGradient { .. });
        let is_converted = image.is_some_and(|image| image.color_space() != ColorSpace::Srgb);
        Ok(PaintUse {
            id,
            is_special: is_converted || program_length > 0 || is_rare_gradient,
            program_length,
            blend: paint.blend.into(),
            texture,
        })
    }

    /// Puts a small image into the atlas. For others, returns the texture
    /// that the batch has to bind.
    fn place_image(
        &mut self,
        paint_id: u32,
        image: &Image,
        caches: &mut Caches,
    ) -> Result<Option<BatchTexture>, Error> {
        if fits_atlas(image) {
            let (width, height) = (image.width(), image.height());
            let pixels = || Content::Pixels(image.pixels().data().to_vec());
            let slot = caches
                .small_images
                .get_or_insert(image.id(), width, height, pixels)?;
            let paint = &mut self.paints[paint_id as usize];
            paint.atlas = [slot.x as i32, slot.y as i32];
            paint.page = slot.page as i32;
            return Ok(None);
        }
        let known = self.images.iter().position(|other| other == image);
        let index = known.unwrap_or_else(|| {
            self.images.push(image.clone());
            self.images.len() - 1
        });
        Ok(Some(BatchTexture::Image(index as u32)))
    }

    fn draw_path(
        &mut self,
        state: &mut State,
        outline: OutlinePath<'_>,
        paint: PaintUse,
        cache: &mut MaskCache,
        merge: bool,
    ) -> Result<(), Error> {
        let OutlinePath {
            path,
            stroke,
            to_device,
        } = outline;
        if state.clip_bounds.is_empty() || to_device.inverse().is_none() {
            return Ok(());
        }
        let visible = state.clip_bounds;
        cache.place(path, stroke, to_device, visible, |mask| {
            let Some((transform_id, _)) = self.prepare(state) else {
                return;
            };
            let (outer_id, bounds) = self.add_mask(mask);
            let shape = Shape {
                rect: Rect::default(),
                outer_id,
                inner_id: NONE,
            };
            self.add_instance(state, &shape, transform_id, bounds, paint, merge);
        })
    }

    fn draw_glyphs(
        &mut self,
        state: &mut State,
        glyphs: &PlacedRun<'_>,
        paint: &Paint,
        used: PaintUse,
        caches: &mut Caches,
        merge: bool,
    ) -> Result<(), Error> {
        let mut result = Ok(());
        place_glyphs(glyphs.run, glyphs.origin, state.transform, |glyph| {
            if result.is_err() {
                return;
            }
            result = match glyph {
                GlyphPlacement::Outline { path, transform } => {
                    let masks = &mut caches.masks;
                    let outline = OutlinePath {
                        path: &path,
                        stroke: glyphs.stroke.as_ref(),
                        to_device: transform,
                    };
                    self.draw_path(state, outline, used, masks, merge)
                }
                GlyphPlacement::Image { image, transform } => {
                    self.draw_glyph_image(state, &image, transform, paint, caches, merge)
                }
            };
        });
        result
    }

    /// Draws a whole image, with one image pixel as the local unit.
    fn draw_glyph_image(
        &mut self,
        state: &State,
        image: &Image,
        to_device: Affine,
        paint: &Paint,
        caches: &mut Caches,
        merge: bool,
    ) -> Result<(), Error> {
        let rect = Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32);
        // Avoids uploads and table entries for hidden glyphs.
        let bounds = to_device.map_rect_bounds(rect);
        if !bounds.intersects(state.clip_bounds.outset(1.0, 1.0)) {
            return Ok(());
        }
        let paint = Paint {
            shader: Shader::image(image.clone()),
            alpha: image_alpha(paint),
            blend: paint.blend,
            style: Style::Fill,
        };
        let factors = shrink_factors(&paint, to_device);
        let used = self.add_paint(&paint, factors, caches)?;
        let shape = Shape {
            rect,
            outer_id: NONE,
            inner_id: NONE,
        };
        let mut state = State {
            transform: to_device,
            prepared: None,
            ..*state
        };
        self.draw(&mut state, &shape, used, merge);
        Ok(())
    }

    fn draw(&mut self, state: &mut State, shape: &Shape, paint: PaintUse, merge: bool) {
        let Some((transform_id, [dx, dy])) = self.prepare(state) else {
            return;
        };
        // Must match how far the vertex shader grows the quad.
        let bounds = state.transform.map_rect_bounds(shape.rect.outset(dx, dy));
        if bounds.is_finite() {
            self.add_instance(state, shape, transform_id, bounds, paint, merge);
        }
    }

    /// Id and local units per pixel of the current transform, adding it to the
    /// table when it is new. `None` when nothing can be drawn with it.
    fn prepare(&mut self, state: &mut State) -> Option<(u32, [f32; 2])> {
        let prepared = state
            .prepared
            .get_or_insert_with(|| prepare(&mut self.transforms, state.transform));
        match *prepared {
            Prepared::Unusable => None,
            Prepared::Ready {
                id,
                units_per_pixel,
            } => Some((id, units_per_pixel)),
        }
    }

    fn add_instance(
        &mut self,
        state: &State,
        shape: &Shape,
        transform_id: u32,
        bounds: Rect,
        paint: PaintUse,
        merge: bool,
    ) {
        let bounds = bounds.intersection(state.clip_bounds);
        if bounds.is_empty() {
            return;
        }
        let mut instance = Self::instance(state, shape, transform_id, paint.id);
        // Clips cost time for every pixel. Most content is not near their edges.
        while let Some(inside) = self.clip_insides.get(instance.clip_id as usize)
            && inside.iter().any(|rect| rect.union(bounds) == *rect)
        {
            instance.clip_id = self.clips[instance.clip_id as usize].parent_id;
        }
        self.push_instance(instance, bounds, paint, merge);
    }

    fn instance(state: &State, shape: &Shape, transform_id: u32, paint_id: u32) -> Instance {
        let (rect, clip) = (shape.rect, state.clip_device);
        Instance {
            rect_local: [rect.left, rect.top, rect.right, rect.bottom],
            clip_device: [clip.left, clip.top, clip.right, clip.bottom],
            transform_id,
            paint_id,
            clip_id: state.clip_id,
            outer_id: shape.outer_id,
            inner_id: shape.inner_id,
        }
    }

    /// `bounds` contains every device pixel that is read or changed.
    fn push_instance(&mut self, instance: Instance, bounds: Rect, paint: PaintUse, merge: bool) {
        // Every clip is checked for every pixel.
        let clips = self.clip_depths.get(instance.clip_id as usize);
        let mut cost = pixels(bounds) * (1.0 + clips.map_or(0.0, |depth| f64::from(*depth)));
        if paint.blend == BatchBlend::Backdrop {
            cost *= BACKDROP_COST;
        }
        if paint.program_length > 0 {
            cost *= PROGRAM_COST + f64::from(paint.program_length);
        }
        if !self.spend(cost) {
            self.refused += 1;
            return;
        }
        let batch = self.assign_batch(paint, bounds, merge);
        self.ordered.push(Placed {
            instance,
            batch,
            #[cfg(test)]
            bounds,
        });
    }

    /// Finds the batch for a command and counts it in.
    ///
    /// The command may only join an older batch if it touches nothing in the
    /// batches it would jump over, so the picture looks as if drawn in order.
    /// Batches of other layers do not matter.
    fn assign_batch(&mut self, paint: PaintUse, bounds: Rect, merge: bool) -> u32 {
        let layer = self.open.last_mut().expect("the target is always open");
        if merge {
            for index in layer.batches.iter().rev().take(MAX_LOOKBACK) {
                let batch = &mut self.batches[*index as usize];
                let textures_fit = match (batch.texture, paint.texture) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                };
                let overlaps = batch.bounds.intersects(bounds);
                let sees_everything = batch.blend != BatchBlend::Backdrop || !overlaps;
                let is_same_kind =
                    batch.blend == paint.blend && batch.is_special == paint.is_special;
                if is_same_kind && textures_fit && sees_everything {
                    batch.bounds = batch.bounds.union(bounds);
                    batch.instances.end += 1;
                    batch.texture = batch.texture.or(paint.texture);
                    return *index;
                }
                if overlaps {
                    break;
                }
            }
        }
        let index = self.batches.len() as u32;
        self.batches.push(Batch {
            blend: paint.blend,
            is_special: paint.is_special,
            texture: paint.texture,
            instances: 0..1,
            bounds,
        });
        layer.batches.push(index);
        index
    }

    /// Counting sort: groups instances by batch, keeping drawing order inside
    /// each one. Until here `Batch::instances` only holds a count, as `0..count`.
    fn group_instances(&mut self) {
        let mut start = 0;
        for batch in &mut self.batches {
            let count = batch.instances.end;
            // `end` is the write position while filling and ends up in place.
            batch.instances = start..start;
            start += count;
        }
        self.instances
            .resize(self.ordered.len(), Instance::zeroed());
        for placed in &self.ordered {
            let range = &mut self.batches[placed.batch as usize].instances;
            self.instances[range.end as usize] = placed.instance;
            range.end += 1;
        }
    }
}

/// Limits of the device and of the caller.
#[derive(Clone, Copy)]
struct LayerLimits {
    /// Width and height of a texture.
    max_size: i32,
    /// Of all textures for layers together.
    max_bytes: u64,
}

/// Zero if it is empty.
fn pixels(area: Rect) -> f64 {
    f64::from(area.width().max(0.0)) * f64::from(area.height().max(0.0))
}

/// Size of the texture for a layer.
fn texture_bytes(region: Rect) -> u64 {
    let (width, height) = texture_size(region.width() as u32, region.height() as u32, u32::MAX);
    u64::from(width) * u64::from(height) * 4
}

/// Size of the texture for the result of a filter pass, which has 16 bits per channel.
fn pass_bytes(pass: &FilterPass) -> u64 {
    let (width, height) = texture_size(pass.size.0, pass.size.1, u32::MAX);
    u64::from(width) * u64::from(height) * 8
}

/// Whether a layer consists of one shape that can just as well be drawn directly
/// with the alpha and the blend mode of the layer. `ops` are those that follow
/// the `SaveLayer`.
///
/// Not for glyphs, which may overlap each other. Not with clips inside, because
/// merging them with those outside could change soft edges.
fn is_single_command(ops: &[Op], picture: &Picture, layer: &LayerPaint) -> bool {
    if !layer.blend.ignores_transparent_source() || !layer.filters.is_empty() {
        return false;
    }
    let start = ops.iter().position(|op| !matches!(op, Op::Concat(_)));
    let Some([first, Op::Restore, ..]) = start.map(|i| &ops[i..]) else {
        return false;
    };
    match first {
        Op::DrawRect { paint, .. }
        | Op::DrawRRect { paint, .. }
        | Op::DrawDRRect { paint, .. }
        | Op::DrawBoxShadow { paint, .. }
        | Op::DrawPath { paint, .. } => {
            picture.paints()[paint.0 as usize].blend == BlendMode::SrcOver
        }
        _ => false,
    }
}

/// Two device rects that a rounded rect covers completely: one between its left and
/// right corners, and one between the upper and the lower ones.
fn uncut_areas(rect: Rect, radii: [pwart_core::Radius; 4], transform: Affine) -> [Rect; 2] {
    if !transform.keeps_axis_alignment() {
        return [Rect::default(); 2];
    }
    let x = radii.iter().fold(0.0, |max: f32, r| max.max(r.x));
    let y = radii.iter().fold(0.0, |max: f32, r| max.max(r.y));
    [(x, 0.0), (0.0, y)].map(|(x, y)| {
        let part = rect.outset(-x, -y);
        if part.is_empty() {
            return Rect::default();
        }
        // Pixels at the edge are only covered in part.
        let device = transform.map_rect_bounds(part).outset(-1.0, -1.0);
        if device.is_empty() {
            Rect::default()
        } else {
            device
        }
    })
}

fn prepare(transforms: &mut Vec<GpuTransform>, transform: Affine) -> Prepared {
    let Some(inverse) = transform.inverse() else {
        return Prepared::Unusable;
    };
    let units_per_pixel = inverse.row_lengths();
    transforms.push(GpuTransform {
        matrix: [transform.a, transform.b, transform.c, transform.d],
        inverse: [inverse.a, inverse.b, inverse.c, inverse.d],
        translation: [transform.e, transform.f],
        units_per_pixel,
    });
    Prepared::Ready {
        id: (transforms.len() - 1) as u32,
        units_per_pixel,
    }
}

fn gpu_rrect(rrect: &RRect) -> GpuRRect {
    let rect = rrect.rect;
    GpuRRect {
        rect: [rect.left, rect.top, rect.right, rect.bottom],
        radii_x: rrect.radii.map(|r| r.x),
        radii_y: rrect.radii.map(|r| r.y),
    }
}

/// Translates a paint, appending the stops of a gradient to `gpu_stops`.
///
/// Every gradient is reduced to a matrix into its own space, where it is always
/// the same: linear runs along x from 0 to 1, radial is the unit circle, conic
/// starts on the x axis. Between two circles, the first is at the origin and the second
/// on the x axis. How far away, and their size, takes the place of `source`.
fn gpu_paint(paint: &Paint, gpu_stops: &mut Vec<GpuStop>, range: ColorRange) -> GpuPaint {
    let base = GpuPaint {
        color: [paint.alpha; 4],
        page: -1,
        blend: paint.blend as u32,
        ..Default::default()
    };
    let (gradient, stops) = match &paint.shader {
        Shader::Solid(color) => {
            return GpuPaint {
                color: color.premultiplied_in(range).map(|v| v * paint.alpha),
                ..base
            };
        }
        Shader::Program {
            program,
            params,
            image,
        } => {
            let first_stop = gpu_stops.len() as u32;
            // Everything is a small whole number, which floats can hold exactly.
            gpu_stops.extend(program.instructions().iter().map(|instruction| {
                let [a, b, c, d] = instruction.args.map(f32::from);
                let operation = f32::from(instruction.operation as u8);
                GpuStop {
                    color: [operation, f32::from(instruction.target), a, b],
                    offset: c,
                    padding: [d, f32::from(instruction.parts), 0.0],
                }
            }));
            gpu_stops.extend(program.values(params).into_iter().map(|color| GpuStop {
                color,
                offset: 0.0,
                padding: [0.0; 3],
            }));
            let size = |image: &Image| [0, 0, image.width() as i32, image.height() as i32];
            return GpuPaint {
                kind: 8,
                sampling: image
                    .as_ref()
                    .map_or(0, |image| gpu_sampling(Sampling::Linear, image, range)),
                source: image.as_ref().map_or([0; 4], size),
                first_stop,
                stop_count: program.instructions().len() as u32,
                ..base
            };
        }
        Shader::Image {
            image,
            source,
            transform,
            tile_x,
            tile_y,
            sampling,
        } => {
            // The picture guarantees a usable transform.
            let inverse = transform.inverse().unwrap_or_default();
            return GpuPaint {
                matrix: [inverse.a, inverse.b, inverse.c, inverse.d],
                origin: [transform.e, transform.f],
                kind: 4,
                sampling: gpu_sampling(*sampling, image, range),
                source: [source.left, source.top, source.width(), source.height()]
                    .map(|v| v as i32),
                tile: [gpu_tile(*tile_x), gpu_tile(*tile_y)],
                ..base
            };
        }
        Shader::LinearGradient {
            start,
            end,
            stops,
            tile,
        } => {
            let dx = f64::from(end.x) - f64::from(start.x);
            let dy = f64::from(end.y) - f64::from(start.y);
            let squared = dx * dx + dy * dy;
            let gradient = GpuPaint {
                matrix: [(dx / squared) as f32, 0.0, (dy / squared) as f32, 0.0],
                origin: [start.x, start.y],
                kind: 1,
                tile: [gpu_tile(*tile), 0],
                ..base
            };
            (gradient, stops)
        }
        Shader::RadialGradient {
            center,
            radius,
            stops,
            tile,
        } => {
            let gradient = GpuPaint {
                matrix: [1.0 / radius.x, 0.0, 0.0, 1.0 / radius.y],
                origin: [center.x, center.y],
                kind: 2,
                tile: [gpu_tile(*tile), 0],
                ..base
            };
            (gradient, stops)
        }
        Shader::TwoCircleGradient {
            start_center,
            start_radius,
            end_center,
            end_radius,
            stops,
            tile,
        } => {
            let from = |a: f32, b: f32| f64::from(b) - f64::from(a);
            let dx = from(start_center.x, end_center.x);
            let dy = from(start_center.y, end_center.y);
            let distance = dx.hypot(dy);
            let growth = from(*start_radius, *end_radius);
            let scale = 1.0 / distance.max(growth.abs());
            let (cos, sin) = if distance > 0.0 {
                (dx / distance, dy / distance)
            } else {
                (1.0, 0.0)
            };
            let circles = [distance, f64::from(*start_radius), growth, 0.0];
            let gradient = GpuPaint {
                matrix: [cos, -sin, sin, cos].map(|v| (v * scale) as f32),
                origin: [start_center.x, start_center.y],
                kind: 6,
                source: circles.map(|v| ((v * scale) as f32).to_bits() as i32),
                tile: [gpu_tile(*tile), 0],
                ..base
            };
            (gradient, stops)
        }
        Shader::ConicGradient {
            center,
            start_angle,
            stops,
        } => {
            let Affine { a, b, c, d, .. } = Affine::rotate(-start_angle);
            let gradient = GpuPaint {
                matrix: [a, b, c, d],
                origin: [center.x, center.y],
                kind: 3,
                ..base
            };
            (gradient, stops)
        }
        other => unimplemented!("{other:?}"),
    };
    let first_stop = gpu_stops.len() as u32;
    gpu_stops.extend(stops.iter().map(|stop| GpuStop {
        color: stop.color.premultiplied_in(range),
        offset: stop.offset,
        padding: [0.0; 3],
    }));
    GpuPaint {
        first_stop,
        stop_count: stops.len() as u32,
        ..gradient
    }
}

/// One bit for the kind of sampling, two for the color space, and one for the range.
fn gpu_sampling(sampling: Sampling, image: &Image, range: ColorRange) -> u32 {
    let sampling = match sampling {
        Sampling::Nearest => 0,
        Sampling::Linear => 1,
    };
    let space = match image.color_space() {
        ColorSpace::Srgb => 0,
        ColorSpace::DisplayP3 => 1,
        ColorSpace::Rec2020 => 2,
    };
    sampling | space << 1 | u32::from(range == ColorRange::Wide) << 3
}

fn gpu_tile(tile: TileMode) -> u32 {
    match tile {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 3,
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use pwart_core::{AlphaType, BoxShadow, Canvas, Color, Filter};
    use pwart_testing::{random_picture, scenes};

    use super::*;

    const VIEWPORT: Rect = Rect::from_ltrb(0.0, 0.0, 400.0, 300.0);
    const OVER: Paint = Paint::fill(Color::BLACK);
    const PLUS: Paint = OVER.with_blend(BlendMode::Plus);

    impl Plan {
        fn layer_of(&self, placed: &Placed) -> usize {
            let mut layers = self.layers.iter();
            layers
                .position(|l| l.batches.contains(&placed.batch))
                .unwrap()
        }
    }

    fn plan(picture: &Picture) -> Plan {
        let mut plan = Plan::default();
        plan.build(picture, VIEWPORT, &mut Caches::new(8192, 256), true, true)
            .unwrap();
        plan
    }

    fn record(f: impl FnOnce(&mut Canvas)) -> Plan {
        let mut canvas = Canvas::new(VIEWPORT);
        f(&mut canvas);
        plan(&canvas.finish())
    }

    fn square(x: f32) -> Rect {
        Rect::from_xywh(x, 10.0, 20.0, 20.0)
    }

    fn batch_sizes(plan: &Plan) -> Vec<usize> {
        plan.batches.iter().map(|b| b.instances.len()).collect()
    }

    #[test]
    fn layouts_match_wgsl() {
        assert_eq!(offset_of!(GpuTransform, translation), 32);
        assert_eq!(size_of::<GpuTransform>(), 48);
        assert_eq!(size_of::<GpuRRect>(), 48);
        assert_eq!(offset_of!(GpuClip, shape_id), 32);
        assert_eq!(offset_of!(GpuMask, page), 24);
        assert_eq!(size_of::<GpuMask>(), 32);
        assert_eq!(size_of::<GpuClip>(), 48);
        assert_eq!(size_of::<GpuShadow>(), 16);
        assert_eq!(offset_of!(GpuPaint, kind), 40);
        assert_eq!(offset_of!(GpuPaint, source), 48);
        assert_eq!(offset_of!(GpuPaint, tile), 64);
        assert_eq!(offset_of!(GpuPaint, first_stop), 72);
        assert_eq!(offset_of!(GpuPaint, atlas), 80);
        assert_eq!(offset_of!(GpuPaint, page), 88);
        assert_eq!(offset_of!(GpuPaint, blend), 92);
        assert_eq!(size_of::<GpuPaint>(), 96);
        assert_eq!(offset_of!(GpuStop, offset), 16);
        assert_eq!(size_of::<GpuStop>(), 32);
        assert_eq!(offset_of!(Instance, clip_device), 16);
        assert_eq!(offset_of!(Instance, transform_id), 32);
        assert_eq!(offset_of!(Instance, inner_id), 48);
        assert_eq!(size_of::<Instance>(), 52);
    }

    #[test]
    fn ten_thousand_rects_fit_in_one_batch() {
        let scene = scenes::find("grid_10000").unwrap();
        let plan = plan(&scene.picture(Affine::IDENTITY));
        assert_eq!(batch_sizes(&plan), [10_000]);
        assert_eq!(plan.transforms.len(), 1);
    }

    #[test]
    fn jumps_over_batches_it_does_not_touch() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.0), &PLUS);
            c.draw_rect(square(200.0), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [2, 1]);
    }

    #[test]
    fn does_not_jump_over_an_overlapping_batch() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.0), &PLUS);
            c.draw_rect(square(110.0), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [1, 1, 1]);
    }

    #[test]
    fn antialiased_edges_count_as_overlap() {
        // The rects are half a pixel apart, but both touch the pixel between.
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.25), &PLUS);
            c.draw_rect(square(120.75), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [1, 1, 1]);
    }

    #[test]
    fn grouping_keeps_drawing_order_inside_a_batch() {
        let plan = record(|c| {
            for i in 0..6 {
                let paint = if i % 2 == 0 { &OVER } else { &PLUS };
                c.draw_rect(square(50.0 * i as f32), paint);
            }
        });
        let lefts: Vec<f32> = plan.instances.iter().map(|i| i.rect_local[0]).collect();
        assert_eq!(lefts, [0.0, 100.0, 200.0, 50.0, 150.0, 250.0]);
        assert_eq!(plan.batches[0].instances, 0..3);
        assert_eq!(plan.batches[1].instances, 3..6);
    }

    #[test]
    fn invisible_commands_are_dropped() {
        let plan = record(|c| {
            c.draw_rect(Rect::from_xywh(-50.0, 0.0, 20.0, 20.0), &OVER);
            c.draw_rect(Rect::from_xywh(0.0, 400.0, 20.0, 20.0), &OVER);
            c.concat(Affine::scale(0.0, 1.0));
            c.draw_rect(square(0.0), &OVER);
        });
        assert!(plan.instances.is_empty());
        assert!(plan.batches.is_empty());
    }

    #[test]
    fn transforms_are_shared_and_restored() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.with_save(|c| {
                c.concat(Affine::translate(0.0, 50.0));
                c.draw_rect(square(0.0), &OVER);
                c.draw_rect(square(50.0), &OVER);
            });
            c.draw_rect(square(50.0), &OVER);
        });
        let ids: Vec<u32> = plan.instances.iter().map(|i| i.transform_id).collect();
        assert_eq!(ids, [0, 1, 1, 0]);
    }

    /// Every overlapping pair must be drawn in its original order.
    #[test]
    fn batching_never_swaps_overlapping_commands() {
        let mut merged_any = false;
        for seed in 0..200 {
            let picture = random_picture(seed, 400.0, 300.0, 60);
            let merged = plan(&picture);
            merged_any |= merged.batches.len() < merged.ordered.len();

            for (i, first) in merged.ordered.iter().enumerate() {
                for second in &merged.ordered[i + 1..] {
                    if merged.layer_of(first) != merged.layer_of(second) {
                        continue;
                    }
                    assert!(
                        first.batch <= second.batch || !first.bounds.intersects(second.bounds),
                        "seed {seed}: {:?} is drawn after {:?}",
                        first.instance,
                        second.instance
                    );
                }
            }
        }
        assert!(merged_any);
    }

    /// `size` decides whether the image goes into the atlas.
    fn image_paint(size: u32) -> Paint {
        let pixels = vec![255; (size * size * 4) as usize];
        let image = Image::from_rgba8(size, size, pixels, AlphaType::Premultiplied).unwrap();
        Paint::new(Shader::image(image))
    }

    #[test]
    fn shapes_and_colors_do_not_split_batches() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rrect(&RRect::uniform(square(5.0), 4.0), &OVER);
            c.concat(Affine::rotate(0.1));
            c.clip_rrect(&RRect::uniform(square(5.0), 4.0));
            c.draw_rect(square(10.0), &image_paint(300));
        });
        assert_eq!(batch_sizes(&plan), [3]);
        assert!(plan.batches[0].texture.is_some());
    }

    #[test]
    fn small_images_share_a_batch() {
        let plan = record(|c| {
            for i in 0..10 {
                c.draw_rect(square(5.0 * i as f32), &image_paint(20));
            }
        });
        assert_eq!(batch_sizes(&plan), [10]);
        assert!(plan.images.is_empty());
        // Every one has a place of its own.
        let places: Vec<_> = plan.paints.iter().map(|p| (p.atlas, p.page)).collect();
        assert!((1..10).all(|i| !places[..i].contains(&places[i])));
    }

    #[test]
    fn different_large_images_split_batches() {
        let (a, b) = (image_paint(300), image_paint(300));
        let plan = record(|c| {
            c.draw_rect(square(0.0), &a);
            c.draw_rect(square(0.0), &b);
            c.draw_rect(square(100.0), &a);
            c.draw_rect(square(0.0), &a);
        });
        // The third jumps over the second batch. The fourth would hide it.
        assert_eq!(batch_sizes(&plan), [2, 1, 1]);
    }

    #[test]
    fn aligned_clips_merge_into_one_rect() {
        let plan = record(|c| {
            c.clip_rect(Rect::from_ltrb(10.0, 10.0, 90.0, 90.0));
            c.concat(Affine::translate(5.0, 0.0));
            c.clip_rect(Rect::from_ltrb(0.0, 20.0, 50.0, 200.0));
            c.draw_rect(square(0.0), &OVER);
        });
        assert_eq!(plan.instances[0].clip_device, [10.0, 20.0, 55.0, 90.0]);
        assert_eq!(plan.instances[0].clip_id, NONE);
        assert!(plan.clips.is_empty());
    }

    #[test]
    fn other_clips_form_a_chain_that_restore_unwinds() {
        let rounded = RRect::uniform(Rect::from_ltrb(0.0, 0.0, 90.0, 90.0), 9.0);
        let plan = record(|c| {
            c.clip_rrect(&rounded);
            c.with_save(|c| {
                c.concat(Affine::rotate(0.1));
                c.clip_rect(rounded.rect);
                c.draw_rect(square(0.0), &OVER);
            });
            c.draw_rect(square(0.0), &OVER);
        });
        let ids: Vec<u32> = plan.instances.iter().map(|i| i.clip_id).collect();
        assert_eq!(ids, [1, 0]);
        assert_eq!(plan.clips[1].parent_id, 0);
        assert_eq!(plan.clips[0].parent_id, NONE);
    }

    #[test]
    fn commands_outside_the_clip_are_dropped() {
        let plan = record(|c| {
            c.clip_rrect(&RRect::uniform(square(0.0), 5.0));
            c.draw_rect(square(100.0), &OVER);
            c.clip_rect(square(200.0));
            c.draw_rect(VIEWPORT, &OVER);
        });
        assert!(plan.instances.is_empty());
    }

    const HALF: LayerPaint = LayerPaint::new().with_alpha(0.5);

    #[test]
    fn layers_are_drawn_before_what_is_around_them() {
        let plan = record(|c| {
            c.with_layer(None, &HALF, |c| {
                c.draw_rect(square(0.0), &OVER);
                c.with_layer(None, &HALF, |c| {
                    c.draw_rect(square(50.0), &OVER);
                    c.draw_rect(square(60.0), &OVER);
                });
            });
        });
        let [inner, outer, target] = &plan.layers[..] else {
            panic!("expected three layers");
        };
        assert_eq!(outer.children, [inner.id]);
        assert_eq!(target.children, [outer.id]);
        // As small as the content, with a pixel of margin.
        assert_eq!(inner.region, Rect::from_ltrb(49.0, 9.0, 81.0, 31.0));
        assert_eq!(outer.region, Rect::from_ltrb(0.0, 9.0, 81.0, 31.0));
        assert_eq!(target.region, VIEWPORT);
    }

    #[test]
    fn a_layer_with_a_single_shape_is_drawn_directly() {
        let plan = record(|c| {
            c.with_layer(None, &HALF, |c| {
                c.concat(Affine::rotate(0.1));
                c.draw_rrect(
                    &RRect::uniform(square(50.0), 5.0),
                    &OVER.clone().with_alpha(0.5),
                );
            });
        });
        assert_eq!(plan.layers.len(), 1);
        let paint = &plan.paints[plan.instances[0].paint_id as usize];
        assert_eq!(paint.color, [0.0, 0.0, 0.0, 0.25]);
    }

    #[test]
    fn layers_that_change_nothing_are_skipped_with_their_content() {
        let content = |c: &mut Canvas| {
            c.with_save(|c| c.draw_rect(square(0.0), &OVER));
            c.draw_rect(square(9.0), &OVER);
        };
        let plan = record(|c| {
            c.with_layer(None, &LayerPaint::new().with_alpha(0.0), content);
            c.with_layer(None, &LayerPaint::new().with_blend(BlendMode::Dst), content);
            c.with_layer(Some(square(5000.0)), &HALF, content);
            c.with_layer(None, &HALF, |_| {});
            c.draw_rect(square(100.0), &OVER);
        });
        assert_eq!(plan.instances.len(), 1);
        assert_eq!(plan.layers.len(), 1);
    }

    #[test]
    fn an_empty_layer_still_erases_if_the_mode_says_so() {
        let plan = record(|c| {
            let mask = LayerPaint::new().with_blend(BlendMode::DstIn);
            c.with_layer(Some(square(100.0)), &mask, |_| {});
        });
        assert_eq!(plan.layers.len(), 2);
        assert_eq!(plan.layers[0].region, square(100.0));
    }

    #[test]
    fn commands_that_read_the_backdrop_share_a_copy_only_if_apart() {
        let multiply = OVER.clone().with_blend(BlendMode::Multiply);
        let screen = OVER.clone().with_blend(BlendMode::Screen);
        let plan = record(|c| {
            c.draw_rect(square(0.0), &multiply);
            c.draw_rect(square(50.0), &screen);
            c.draw_rect(square(100.0), &multiply);
            // Overlaps the first, and has to see it.
            c.draw_rect(square(10.0), &multiply);
        });
        assert_eq!(batch_sizes(&plan), [3, 1]);
        assert!(plan.batches.iter().all(|b| b.blend == BatchBlend::Backdrop));
    }

    #[test]
    fn shadows_share_a_batch_with_their_boxes() {
        let plan = record(|c| {
            for i in 0..10 {
                let shape = RRect::uniform(square(30.0 * i as f32), 5.0);
                let shadow = BoxShadow {
                    offset: Point::new(0.0, 3.0),
                    blur_sigma: 4.0,
                    spread: 0.0,
                    color: Color::BLACK,
                    inset: false,
                };
                c.draw_box_shadow(&shape, &shadow);
                c.draw_rrect(&shape, &OVER);
            }
        });
        assert_eq!(batch_sizes(&plan), [20]);
        assert_eq!(plan.shadows.len(), 10);
    }

    #[test]
    fn filtered_layers_include_what_can_be_blurred_into_view() {
        let blur = LayerPaint::new().with_filter(Filter::Blur(5.0));
        let plan = record(|c| {
            c.clip_rect(square(100.0));
            c.with_layer(None, &blur, |c| {
                c.draw_rect(VIEWPORT.outset(99.0, 99.0), &OVER)
            });
        });
        // Three standard deviations more than the clip, which has a margin of one. And
        // four blocks of two pixels, because this blur works on a smaller copy.
        assert_eq!(plan.layers[0].region, square(100.0).outset(24.0, 24.0));
        assert_eq!(plan.instances[1].rect_local, [99.0, 9.0, 121.0, 31.0]);
    }

    /// The clip hides everything but the left end. Still, all of the shape is read,
    /// so what lies there has to be drawn first.
    #[test]
    fn backdrop_filters_come_after_everything_they_read() {
        let plan = record(|c| {
            c.filter_backdrop(&RRect::uniform(square(300.0), 0.0), &[Filter::Blur(2.0)]);
            c.draw_rect(square(80.0), &PLUS);
            c.with_save(|c| {
                c.clip_rect(square(0.0));
                let wide = Rect::from_ltrb(0.0, 10.0, 100.0, 30.0);
                c.filter_backdrop(&RRect::uniform(wide, 0.0), &[Filter::Blur(2.0)]);
            });
            c.draw_rect(square(80.0), &PLUS);
        });
        assert_eq!(batch_sizes(&plan), [1, 1, 1, 1]);
        assert_eq!(
            plan.backdrops[1].area,
            Rect::from_ltrb(0.0, 10.0, 100.0, 30.0)
        );
    }

    #[test]
    fn unreadable_targets_are_replaced_by_a_layer_only_if_needed() {
        let build = |blend| {
            let mut canvas = Canvas::new(VIEWPORT);
            canvas.draw_rect(square(0.0), &OVER.clone().with_blend(blend));
            let mut plan = Plan::default();
            let caches = &mut Caches::new(8192, 256);
            plan.build(&canvas.finish(), VIEWPORT, caches, true, false)
                .unwrap();
            plan
        };
        let plain = build(BlendMode::Plus);
        assert!(!plain.avoids_reading_target() && plain.layers.len() == 1);
        let multiply = build(BlendMode::Multiply);
        assert!(multiply.avoids_reading_target());
        assert_eq!(multiply.layers[0].starts_with, Start::Target);
        assert_eq!(multiply.layers[0].region, VIEWPORT);
    }
}
