use crate::epoch::{EngineEpoch, EpochFence};
use crate::wire::{Cursor, DecodeError, Out};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceHandle {
    MacOsCaContext {
        context_id: u32,
        width: u32,
        height: u32,
        scale_bits: u32,
    },
    WindowsDxgiHandle {
        shared_handle: u64,
        adapter_luid: u64,
        width: u32,
        height: u32,
        scale_bits: u32,
    },
    LinuxDmaBuf {
        fourcc: u32,
        modifier: u64,
        width: u32,
        height: u32,
        stride: u32,
        offset: u32,
        scale_bits: u32,
    },
}

const TAG_MAC: u8 = 1;
const TAG_WINDOWS: u8 = 2;
const TAG_LINUX: u8 = 3;

impl SurfaceHandle {
    pub fn size(&self) -> (u32, u32) {
        match *self {
            SurfaceHandle::MacOsCaContext { width, height, .. }
            | SurfaceHandle::WindowsDxgiHandle { width, height, .. }
            | SurfaceHandle::LinuxDmaBuf { width, height, .. } => (width, height),
        }
    }

    pub fn scale(&self) -> f32 {
        match *self {
            SurfaceHandle::MacOsCaContext { scale_bits, .. }
            | SurfaceHandle::WindowsDxgiHandle { scale_bits, .. }
            | SurfaceHandle::LinuxDmaBuf { scale_bits, .. } => f32::from_bits(scale_bits),
        }
    }

    pub(crate) fn encode(&self, out: &mut Out) {
        match *self {
            SurfaceHandle::MacOsCaContext {
                context_id,
                width,
                height,
                scale_bits,
            } => {
                out.u8(TAG_MAC)
                    .u32(context_id)
                    .u32(width)
                    .u32(height)
                    .u32(scale_bits);
            }
            SurfaceHandle::WindowsDxgiHandle {
                shared_handle,
                adapter_luid,
                width,
                height,
                scale_bits,
            } => {
                out.u8(TAG_WINDOWS)
                    .u64(shared_handle)
                    .u64(adapter_luid)
                    .u32(width)
                    .u32(height)
                    .u32(scale_bits);
            }
            SurfaceHandle::LinuxDmaBuf {
                fourcc,
                modifier,
                width,
                height,
                stride,
                offset,
                scale_bits,
            } => {
                out.u8(TAG_LINUX)
                    .u32(fourcc)
                    .u64(modifier)
                    .u32(width)
                    .u32(height)
                    .u32(stride)
                    .u32(offset)
                    .u32(scale_bits);
            }
        }
    }

    pub(crate) fn decode(cursor: &mut Cursor<'_>) -> Result<Self, DecodeError> {
        match cursor.u8()? {
            TAG_MAC => Ok(SurfaceHandle::MacOsCaContext {
                context_id: cursor.u32()?,
                width: cursor.u32()?,
                height: cursor.u32()?,
                scale_bits: cursor.u32()?,
            }),
            TAG_WINDOWS => Ok(SurfaceHandle::WindowsDxgiHandle {
                shared_handle: cursor.u64()?,
                adapter_luid: cursor.u64()?,
                width: cursor.u32()?,
                height: cursor.u32()?,
                scale_bits: cursor.u32()?,
            }),
            TAG_LINUX => Ok(SurfaceHandle::LinuxDmaBuf {
                fourcc: cursor.u32()?,
                modifier: cursor.u64()?,
                width: cursor.u32()?,
                height: cursor.u32()?,
                stride: cursor.u32()?,
                offset: cursor.u32()?,
                scale_bits: cursor.u32()?,
            }),
            tag => Err(DecodeError::UnknownTag(tag)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceFrame {
    pub epoch: EngineEpoch,
    pub tab: u64,
    pub frame_seq: u64,
    pub handle: SurfaceHandle,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SurfaceSlot {
    latest: Option<SurfaceFrame>,
}

impl SurfaceSlot {
    pub fn offer(&mut self, fence: &mut EpochFence, frame: SurfaceFrame) -> bool {
        if !fence.admit(frame.epoch).admitted() {
            return false;
        }
        match self.latest {
            Some(held)
                if held.epoch == frame.epoch
                    && held.tab == frame.tab
                    && held.frame_seq >= frame.frame_seq =>
            {
                false
            }
            _ => {
                self.latest = Some(frame);
                true
            }
        }
    }

    pub fn latest(&self, fence: &EpochFence) -> Option<SurfaceFrame> {
        self.latest.filter(|frame| frame.epoch == fence.current())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(epoch: u64, frame_seq: u64) -> SurfaceFrame {
        SurfaceFrame {
            epoch: EngineEpoch(epoch),
            tab: 1,
            frame_seq,
            handle: SurfaceHandle::MacOsCaContext {
                context_id: 7,
                width: 800,
                height: 600,
                scale_bits: 2.0f32.to_bits(),
            },
        }
    }

    #[test]
    fn a_surface_from_a_dead_engine_never_replaces_or_outlives_the_new_one() {
        let mut fence = EpochFence::default();
        let mut slot = SurfaceSlot::default();
        assert!(slot.offer(&mut fence, frame(1, 5)));
        assert!(!slot.offer(&mut fence, frame(1, 4)));
        fence.observe(EngineEpoch(2));
        assert_eq!(slot.latest(&fence), None);
        assert!(!slot.offer(&mut fence, frame(1, 9)));
        assert!(slot.offer(&mut fence, frame(2, 1)));
        assert_eq!(slot.latest(&fence), Some(frame(2, 1)));
    }

    #[test]
    fn every_handle_round_trips() {
        let handles = [
            SurfaceHandle::MacOsCaContext {
                context_id: 1,
                width: 2,
                height: 3,
                scale_bits: 4,
            },
            SurfaceHandle::WindowsDxgiHandle {
                shared_handle: u64::MAX,
                adapter_luid: 9,
                width: 2,
                height: 3,
                scale_bits: 4,
            },
            SurfaceHandle::LinuxDmaBuf {
                fourcc: 0x3432_5241,
                modifier: 7,
                width: 2,
                height: 3,
                stride: 8,
                offset: 0,
                scale_bits: 4,
            },
        ];
        for handle in handles {
            let mut out = Out::new();
            handle.encode(&mut out);
            let mut cursor = Cursor::new(&out.bytes);
            assert_eq!(SurfaceHandle::decode(&mut cursor), Ok(handle));
            assert_eq!(cursor.finish(), Ok(()));
        }
    }
}
