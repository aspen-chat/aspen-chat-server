//! Aspen fork: the textures of live images ([`gpui::LiveImage`]), each filled from its page's
//! `<video>` by the browser, which copies a frame it decoded on the GPU without its leaving there.
//! Each has the atlas's part for a picture of its own: a tile that is the whole of a texture, drawn
//! by the pipeline that draws every picture.

use crate::wgpu_atlas::WgpuTextureInfo;
use gpui::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, DevicePixels, LiveImage, Point, Scene,
    Size, TileId, WeakLiveImage,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use web_sys::{HtmlMediaElement, HtmlVideoElement, VideoFrame, WebGl2RenderingContext};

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
    /// Set once the GPU has done the newest frame submitted while a live image has a texture,
    /// whatever the frame draws: a copy would wait behind any of them.
    done: Option<Arc<AtomicBool>>,
}

struct LiveTexture {
    id: u32,
    image: WeakLiveImage,
    size: Size<DevicePixels>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    copying: Copying,
    /// Whether a frame has been copied here.
    filled: bool,
}

/// How a frame is copied into a texture.
enum Copying {
    /// By `texImage2D`, into a texture of this module's own. The browser copies a frame on the GPU
    /// for that call alone: for `texSubImage2D`, the one wgpu's textures take, whose storage cannot
    /// be given again, Chromium draws the frame in main memory first, which holds the page for
    /// milliseconds where this takes a tenth of one.
    WebGl {
        context: WebGl2RenderingContext,
        texture: web_sys::WebGlTexture,
    },
    /// By `copyExternalImageToTexture`.
    WebGpu,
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
        let (texture, copying) = texture(device, width, height)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.textures.push(LiveTexture {
            id,
            image: image.downgrade(),
            size,
            texture,
            view,
            copying,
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
    ///
    /// The window draws nothing while the GPU still draws an earlier frame ([`Self::caught_up`])
    /// unless the platform needs a frame at once, as for a resize. In such a frame a texture
    /// already filled keeps what it has and its image asks for a frame of its own, which waits
    /// until the GPU has caught up, so the video's work is not put ahead of what the window needs.
    /// A texture not yet filled takes its first frame at once, lest the picture draw nothing.
    pub(crate) fn fill(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) {
        if self.textures.is_empty() {
            return;
        }
        let caught_up = self.caught_up(device);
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
            if held.filled && !image.fresh() {
                continue;
            }
            if held.filled && !caught_up {
                image.present_later();
            } else if copy(queue, image.video(), held) {
                image.set_drawn();
                held.filled = true;
            }
        }
    }

    /// Notes that the frame [`Self::fill`] was called for has been submitted.
    pub(crate) fn submitted(&mut self, queue: &wgpu::Queue) {
        if self.textures.is_empty() {
            return;
        }
        let done = Arc::new(AtomicBool::new(false));
        self.done = Some(done.clone());
        queue.on_submitted_work_done(move || done.store(true, Ordering::Release));
    }

    /// Whether the GPU has done the newest frame submitted since a live image had a texture. While
    /// it has not, another frame would only queue behind it, and what the user does next behind
    /// both.
    pub(crate) fn caught_up(&self, device: &wgpu::Device) -> bool {
        self.done.as_ref().is_none_or(|done| {
            // Answers of the GPU reach the page only as it asks, on WebGL.
            if let Err(error) = device.poll(wgpu::PollType::Poll) {
                log::warn!("could not ask the GPU for the frames it has drawn: {error}");
            }
            done.load(Ordering::Acquire)
        })
    }

    /// Lets go of the textures whose images are gone.
    pub(crate) fn sweep(&mut self) {
        self.textures.retain(|held| held.image.upgrade().is_some());
    }

    /// Lets go of every texture, as those of a device that is lost; an image painted again is given
    /// another.
    pub(crate) fn clear(&mut self) {
        self.done = None;
        for held in self.textures.drain(..) {
            if let Some(image) = held.image.upgrade() {
                image.set_shown(false);
            }
        }
    }
}

/// An empty texture for frames of `width` by `height`, and how they are copied into it. `None` if
/// WebGL has no texture to give, as once its context is lost.
fn texture(device: &wgpu::Device, width: u32, height: u32) -> Option<(wgpu::Texture, Copying)> {
    let mut description = wgpu::TextureDescriptor {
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
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    // SAFETY: only the context is taken of the device, and nothing of its is destroyed.
    let Some(webgl) = (unsafe { device.as_hal::<wgpu::hal::api::Gles>() }) else {
        // WebGPU draws the copy into the texture, so it asks for both uses.
        description.usage |=
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT;
        return Some((device.create_texture(&description), Copying::WebGpu));
    };
    let context = webgl.context().webgl2_context.clone();
    let texture = context.create_texture()?;
    context.bind_texture(WebGl2RenderingContext::TEXTURE_2D, Some(&texture));
    context
        .tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
            WebGl2RenderingContext::TEXTURE_2D,
            0,
            WebGl2RenderingContext::RGBA as i32,
            width as i32,
            height as i32,
            0,
            WebGl2RenderingContext::RGBA,
            WebGl2RenderingContext::UNSIGNED_BYTE,
            None,
        )
        .ok()?;
    let held = webgl.texture_from_webgl_handle(
        texture.clone(),
        &wgpu::hal::TextureDescriptor {
            label: description.label,
            size: description.size,
            mip_level_count: description.mip_level_count,
            sample_count: description.sample_count,
            dimension: description.dimension,
            format: description.format,
            usage: wgpu::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
            texture_binding_view_dimension: description.texture_binding_view_dimension,
        },
        wgpu::TextureViewDimension::D2,
        Some(Box::new({
            let (context, texture) = (context.clone(), texture.clone());
            move || context.delete_texture(Some(&texture))
        })),
    );
    // SAFETY: the texture is of this device's context and as described, and WebGL gave it zeros.
    let wrapped = unsafe {
        device.create_texture_from_hal::<wgpu::hal::api::Gles>(
            held,
            &description,
            wgpu::TextureUses::RESOURCE,
            true,
        )
    };
    Some((wrapped, Copying::WebGl { context, texture }))
}

/// Copies what `video` shows into `held`, if it has a frame of that size.
fn copy(queue: &wgpu::Queue, video: &HtmlVideoElement, held: &LiveTexture) -> bool {
    if video.ready_state() < HtmlMediaElement::HAVE_CURRENT_DATA
        || (video.video_width() as i32, video.video_height() as i32)
            != (held.size.width.0, held.size.height.0)
    {
        return false;
    }
    match &held.copying {
        Copying::WebGl { context, texture } => {
            context.bind_texture(WebGl2RenderingContext::TEXTURE_2D, Some(texture));
            context
                .tex_image_2d_with_u32_and_u32_and_html_video_element(
                    WebGl2RenderingContext::TEXTURE_2D,
                    0,
                    WebGl2RenderingContext::RGBA as i32,
                    WebGl2RenderingContext::RGBA,
                    WebGl2RenderingContext::UNSIGNED_BYTE,
                    video,
                )
                .is_ok()
        }
        Copying::WebGpu => {
            // WebGPU throws at a frame the browser cannot hand over, which wgpu does not expect, so
            // one is first had of it.
            match VideoFrame::new_with_html_video_element(video) {
                Ok(frame) => frame.close(),
                Err(_) => return false,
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
    }
}
