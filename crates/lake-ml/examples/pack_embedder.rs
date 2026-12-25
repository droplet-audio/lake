//! Writes the smaller weights file of the sorting and search model
//! (multilingual-e5-base) that `models/manifest.toml` names.
//!
//! ```sh
//! cargo run --release -p lake-ml --no-default-features --example pack_embedder -- \
//!     model.safetensors model.gguf
//! ```
//!
//! `model.safetensors` is the model's weights as floats (the file Lake 0.4
//! downloaded). In the GGUF file:
//!
//! - the word table, 192 million of the model's 278 million weights, is stored
//!   at 8 bits a weight, in blocks of 32 that each carry their own scale
//!   (Q8_0). A text only reads the rows of its own words, so the rounding
//!   averages out over a sentence;
//! - every other matrix stays 16-bit floats, which hold each value of the
//!   original exactly. At 8 bits the encoder's matrices shift every vector
//!   the same way, enough to move the router's labels (docs/ROUTER.md);
//! - biases and layer norms are 32-bit floats;
//! - tensors the encoder never reads (the pooler, the list of position
//!   numbers) are left out.
//!
//! The same input gives the same file, byte for byte.
use std::path::Path;

use anyhow::{bail, Context, Result};
use candle_core::quantized::{gguf_file, GgmlDType, QTensor};
use candle_core::{DType, Device};

/// How a tensor is stored.
fn kind(name: &str, rank: usize) -> GgmlDType {
    if name == "embeddings.word_embeddings.weight" {
        GgmlDType::Q8_0
    } else if rank == 2 {
        GgmlDType::F16
    } else {
        GgmlDType::F32
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [src, dst] = args.as_slice() else {
        bail!("usage: pack_embedder <model.safetensors> <model.gguf>");
    };
    let mut tensors: Vec<_> = candle_core::safetensors::load(Path::new(src), &Device::Cpu)
        .with_context(|| format!("read {src}"))?
        .into_iter()
        .filter(|(name, _)| {
            (name.starts_with("embeddings.") || name.starts_with("encoder."))
                && name != "embeddings.position_ids"
        })
        .collect();
    tensors.sort_by(|a, b| a.0.cmp(&b.0));
    let mut packed = Vec::with_capacity(tensors.len());
    let (mut weights, mut at_8_bits) = (0usize, 0usize);
    for (name, tensor) in &tensors {
        let kind = kind(name, tensor.rank());
        weights += tensor.elem_count();
        if kind == GgmlDType::Q8_0 {
            at_8_bits += tensor.elem_count();
        }
        let floats = tensor.to_dtype(DType::F32)?;
        packed.push((
            name.as_str(),
            QTensor::quantize(&floats, kind).with_context(|| format!("pack {name}"))?,
        ));
    }
    let named: Vec<(&str, &QTensor)> = packed.iter().map(|(n, t)| (*n, t)).collect();
    let mut out = std::fs::File::create(dst).with_context(|| format!("create {dst}"))?;
    gguf_file::write(&mut out, &[], &named)?;
    println!(
        "{} tensors, {weights} weights, {at_8_bits} of them at 8 bits, {} bytes",
        named.len(),
        out.metadata()?.len()
    );
    Ok(())
}
