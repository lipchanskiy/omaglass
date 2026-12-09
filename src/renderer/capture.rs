use anyhow::{Context, Result};
use memmap2::MmapMut;
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, FromRawFd};
use wayland_client::protocol::{wl_buffer, wl_shm, wl_shm_pool};
use wayland_client::{Dispatch, QueueHandle};

/// Backing shared memory buffer for a single captured virtual output frame.
pub struct ShmFrameBuffer {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: wl_shm::Format,
    _file: File,
    pub mmap: MmapMut,
    pub pool: wl_shm_pool::WlShmPool,
    pub buffer: wl_buffer::WlBuffer,
}

impl ShmFrameBuffer {
    pub fn new<S>(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<S>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self>
    where
        S: Dispatch<wl_shm_pool::WlShmPool, ()> + Dispatch<wl_buffer::WlBuffer, ()> + 'static,
    {
        let size = (stride as usize) * (height as usize);
        let name = CString::new("omaglass-capture").unwrap();
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return Err(std::io::Error::last_os_error()).context("memfd_create failed");
        }
        let file = unsafe { File::from_raw_fd(raw_fd) };
        file.set_len(size as u64)
            .context("failed sizing capture memfd")?;
        let mmap = unsafe { MmapMut::map_mut(&file).context("mmap capture buffer failed")? };

        let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );

        Ok(Self {
            width,
            height,
            stride,
            format,
            _file: file,
            mmap,
            pool,
            buffer,
        })
    }

    pub fn matches(&self, width: u32, height: u32, stride: u32, format: wl_shm::Format) -> bool {
        self.width == width && self.height == height && self.stride == stride && self.format == format
    }

    pub fn needs_rb_swizzle(&self) -> bool {
        matches!(
            self.format,
            wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888
        )
    }
}

impl Drop for ShmFrameBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}
