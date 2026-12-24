use std::sync::Arc;

/// A finished picture, as JPEG bytes. A clone is cheap, so a loop can send the same picture again.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture(Arc<[u8]>);

impl Picture {
    pub fn from_jpeg(bytes: Vec<u8>) -> Self {
        Self(bytes.into())
    }

    /// Makes the JPEG from RGB pixels (3 bytes for each pixel).
    pub fn from_rgb(width: u16, height: u16, rgb: &[u8], quality: u8) -> anyhow::Result<Self> {
        anyhow::ensure!(
            rgb.len() == width as usize * height as usize * 3,
            "{} bytes is not a {width}x{height} RGB picture",
            rgb.len()
        );
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, quality).encode(
            rgb,
            width,
            height,
            jpeg_encoder::ColorType::Rgb,
        )?;
        Ok(Self::from_jpeg(out))
    }

    pub fn jpeg(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} bytes)", self.0.len())
    }
}
