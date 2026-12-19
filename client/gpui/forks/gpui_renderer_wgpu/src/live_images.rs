//! Aspen fork: the textures of live images ([`gpui::LiveImage`]), each filled from its page's
//! `<video>` by the browser, which copies a frame it decoded on the GPU without its leaving there.
//! Each has the atlas's part for a picture of its own: a tile that is the whole of a texture, drawn
//! by the pipeline that draws every picture.

use crate::wgpu_atlas::WgpuTextureInfo;
use gpui::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, LiveImage, Point, Scene,
    Size, TileId, WeakLiveImage,
};

/// The texture ids from here on are live images', which no atlas texture reaches: each is given
/// once, so a tile of one let go draws nothing, whatever was made since.
const FIRST_ID: u32 = 1 << 31;

/// WebGPU and WebGL2 both take a browser's copy of a video into this.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Default)]
pub(crate) struct LiveImages {
    textures: Vec<LiveTexture>,
    /// How many ids have been given.
    given: u32,
}

struct LiveTexture {
    id: u32,
    image: WeakLiveImage,
    size: Size<DevicePixels>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Whether a frame has been copied here.
    filled: bool,
}

impl LiveTexture {
    fn tile(&self) -> AtlasTile {
        AtlasTile {
            texture_id: texture_id(self.id),
            tile_id: TileId(self.id),
            padding: 0,
            bounds: Bounds {
                origin: Point::default(),
                size: self.size,
            },
        }
    }
}

/// WebGPU would keep the memory until the page's next garbage collection.
impl Drop for LiveTexture {
    fn drop(&mut self) {
        self.texture.destroy();
    }
}

fn texture_id(index: u32) -> AtlasTextureId {
    AtlasTextureId {
        index,
        kind: AtlasTextureKind::Polychrome,
    }
}

pub(crate) fn is_live(id: AtlasTextureId) -> bool {
    id.kind == AtlasTextureKind::Polychrome && id.index >= FIRST_ID
}

impl LiveImages {
    /// The tile of `image` at the size it has now, whose texture replaces one of another size.
    pub(crate) fn tile(
        &mut self,
        device: &wgpu::Device,
        max_texture_size: u32,
        image: &LiveImage,
    ) -> Option<AtlasTile> {
        let size = image.size();
        if let Some(held) = self.textures.iter().position(|held| held.image.is(image)) {
            if self.textures[held].size == size {
                return Some(self.textures[held].tile());
            }
            self.textures.swap_remove(held);
        }
        let sides = [size.width.0, size.height.0].map(|side| {
            u32::try_from(side)
                .ok()
                .filter(|side| *side <= max_texture_size)
        });
        let [Some(width @ 1..), Some(height @ 1..)] = sides else {
            return None;
        };
        let id = FIRST_ID.checked_add(self.given)?;
        self.given += 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("live_image"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            // WebGPU draws the copy into the texture, so it asks for both uses.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.textures.push(LiveTexture {
            id,
            image: image.downgrade(),
            size,
            texture,
            view,
            filled: false,
        });
        self.textures.last().map(LiveTexture::tile)
    }

    pub(crate) fn texture_info(&self, id: AtlasTextureId) -> Option<WgpuTextureInfo> {
        let held = self.textures.iter().find(|held| held.id == id.index)?;
        Some(WgpuTextureInfo {
            view: held.view.clone(),
            // The id is given once, so it tells textures apart by itself.
            generation: 0,
        })
    }

    pub(crate) fn texture_bytes(&self, id: AtlasTextureId) -> usize {
        self.textures
            .iter()
            .find(|held| held.id == id.index)
            .map_or(0, |held| {
                held.size.width.0 as usize * held.size.height.0 as usize * 4
            })
    }

    /// Copies the newest frame of every image `scene` draws that has one its texture lacks, and
    /// tells each image whether it is drawn. A frame of another size than the texture's waits for
    /// the picture to be painted again, the last one standing until then.
    pub(crate) fn fill(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) {
        if self.textures.is_empty() {
            return;
        }
        let checked = device.adapter_info().backend == wgpu::Backend::BrowserWebGpu;
        for held in &mut self.textures {
            let Some(image) = held.image.upgrade() else {
                continue;
            };
            let shown = scene
                .polychrome_sprites
                .iter()
                .any(|sprite| sprite.tile.texture_id == texture_id(held.id));
            image.set_shown(shown);
            if !shown {
                continue;
            }
            if (image.fresh() || !held.filled) && copy(queue, image.video(), held, checked) {
                image.set_drawn();
                held.filled = true;
            }
        }
    }

    /// Lets go of the textures whose images are gone.
    pub(crate) fn sweep(&mut self) {
        self.textures.retain(|held| held.image.upgrade().is_some());
    }

    /// Lets go of every texture, as those of a device that is lost; an image painted again is given
    /// another.
    pub(crate) fn clear(&mut self) {
        for held in self.textures.drain(..) {
            if let Some(image) = held.image.upgrade() {
                image.set_shown(false);
            }
        }
    }
}

/// Copies what `video` shows into `held`, if it has a frame of that size. WebGPU throws at a frame
/// the browser cannot hand over, which wgpu does not expect, so one is first had of it where
/// `checked`; WebGL draws nothing of it.
fn copy(
    queue: &wgpu::Queue,
    video: &web_sys::HtmlVideoElement,
    held: &LiveTexture,
    checked: bool,
) -> bool {
    if video.ready_state() < web_sys::HtmlMediaElement::HAVE_CURRENT_DATA
        || (video.video_width() as i32, video.video_height() as i32)
            != (held.size.width.0, held.size.height.0)
    {
        return false;
    }
    if checked {
        match web_sys::VideoFrame::new_with_html_video_element(video) {
            Ok(frame) => frame.close(),
            Err(_) => return false,
        }
    }
    queue.copy_external_image_to_texture(
        &wgpu::CopyExternalImageSourceInfo {
            source: wgpu::ExternalImageSource::HTMLVideoElement(video.clone()),
            origin: wgpu::Origin2d::ZERO,
            flip_y: false,
        },
        wgpu::CopyExternalImageDestInfo {
            texture: &held.texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
            color_space: wgpu::PredefinedColorSpace::Srgb,
            premultiplied_alpha: false,
        },
        held.texture.size(),
    );
    true
}
