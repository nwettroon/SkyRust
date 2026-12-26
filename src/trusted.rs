//! What the downloaded programs and models must look like, byte for byte. A file that is broken, or was swapped on its
//! server, is thrown away before anything runs it. Every address names one fixed version, so an update there cannot
//! make a new installation fail; a newer version needs a new address and a new line here.

use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};

pub const OLLAMA: &str = "https://github.com/ollama/ollama/releases/download/v0.40.25/ollama-windows-amd64.zip";

/// End of the address, SHA-256 of the file.
const FILES: &[(&str, &str)] = &[
    ("v0.40.25/ollama-windows-amd64.zip", "200af8fb0c11526e1f35fff6302edd18908e571da77d30a228eeed49a73b0ec1"),
    ("b13638/cudart-llama-bin-win-cuda-12.4-x64.zip", "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6"),
    ("b13638/llama-b13638-bin-win-cuda-12.4-x64.zip", "b61648ac87e04f2018376203949dcdc407aa9f244b27f1a416eefe85d1f06364"),
    ("b13638/llama-b13638-bin-win-vulkan-x64.zip", "3fcf65cb3fcf67e4d8f5aef195891af0b5f789bd2da34deddda16f36cd773b05"),
    ("v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MD-Release.tar.bz2", "5a1ad01f99cc4ccb4dfd2078d55bd96a3b22b369e9c55d293202f5851919a84a"),
    ("v0.6.0/transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz", "d30604227513b5b6545544940806379b5d4e2349efd47265d4db6611cdab453f"),
    ("b5907/whisper-bin-x64.zip", "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b"),
    ("2023.11.14-2/piper_windows_amd64.zip", "f3c58906402b24f3a96d92145f58acba6d86c9b5db896d207f78dc80811efcea"),
    ("/ggml-large-v3-turbo-q5_0.bin", "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"),
    ("/ggml-small-q5_1.bin", "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
    ("/ar_JO-kareem-medium.onnx", "4b8adef5312e5fce20abb2b10a2426f423b83a662e1dbb32aa12127a4af38bca"),
    ("/ar_JO-kareem-medium.onnx.json", "09f4f2134f392f7bd006708252bead7e0b836c51d368df0133dbd0f8efce3f22"),
    ("/cohere-transcribe-arabic-07-2026-Q4_K_M.gguf", "4671080cd10ffc6166e1e1b36216f9b51e1455f170d55c59cff7b81332ad4621"),
    ("/LFM3-Omni-2B-Q8_0.gguf", "59118f661eaacb93d204723d76355b53347f0940b508c11412f6290fd49158d4"),
    ("/LFM3-Omni-2B-Q4_K_M.gguf", "9f8d30e9d4fd7a9349d586e077988229b3ca0a0e4ad730897563d1eccc9893e2"),
    ("/mmproj-LFM3-Omni-2B-Q8_0.gguf", "8a25f9d1931244429de404fccacfb7fb933970a36aa5688d2f5069f29c6b27b1"),
    // Nemotron
    ("/tokens.txt", "dc0b4584ab2e4ddbf888425c076c61b736e7356a015250db7d307e6f1a8188ff"),
    ("/joiner.int8.onnx", "a35eac38a22ebceb04d230ed7afe0d68f446ba6914a036b97f14fece95967e23"),
    ("/decoder.int8.onnx", "0be9702c2f427a2b6bb241d298e0d3836a558de1f5b9fd3018f1cce6e2b3fa98"),
    ("/encoder.int8.onnx", "7d932213491ad355c6e5576705dc3494731a52af87d7a1b954559340147909d8"),
    // Supertonic
    ("/tts.json", "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09"),
    ("/unicode_indexer.bin", "8402ca48e5189a8950138580b0fff64db6f072f24ac07cd54ba8b2fbb9883b30"),
    ("/voice.bin", "67d5209b0ee8ce6c74105ffbe12fe6a7628aea3b4ba2fcb308a4a67938a93ce8"),
    ("/duration_predictor.int8.onnx", "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db"),
    ("/vocoder.int8.onnx", "e923d60f53f95eb1ce235f1dc33ec56d9c057823c96fa6f8acf98f32b0da6152"),
    ("/text_encoder.int8.onnx", "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff"),
    ("/vector_estimator.int8.onnx", "20cd86fa5c6effedfda0e7cffe5b0569ca401c440a0c3a1d72bf39286c0db3fd"),
];

fn known(url: &str) -> Option<&'static str> {
    FILES.iter().find(|(end, _)| url.ends_with(end)).map(|f| f.1)
}

/// Works along while the file is coming in.
pub struct Check {
    sum: Sha256,
    want: Option<&'static str>,
    own: bool,
}

impl Check {
    pub fn new(url: &str) -> Self {
        // An address the user set in the environment is the user's own responsibility
        let own = std::env::var("SKYRUST_OLLAMA_ZIP").is_ok_and(|u| u == url);
        Check { sum: Sha256::new(), want: known(url), own }
    }

    pub fn add(&mut self, bytes: &[u8]) {
        self.sum.update(bytes);
    }

    pub fn is_right(self, url: &str) -> Result<()> {
        if self.own {
            return Ok(());
        }
        let got: String = self.sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
        ensure!(self.want == Some(got.as_str()), "الملف اللي نزل مو مطابق للأصلي، فما استخدمته. جرّب مرة ثانية: {url}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_file_is_refused() {
        let check = |url: &str, bytes: &[u8]| {
            let mut c = Check::new(url);
            bytes.chunks(3).for_each(|b| c.add(b));
            c.is_right(url)
        };
        assert!(check(OLLAMA, b"something else").is_err());
        assert!(check("https://example.com/unknown.zip", b"abc").is_err());
        let sum: String = {
            let mut c = Check::new("");
            c.add(b"abc");
            c.sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
        };
        assert_eq!(sum, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn every_download_is_known_and_fixed() {
        for url in crate::cohere::urls().into_iter().chain(crate::nemotron::urls()).chain(crate::supertonic::urls()).chain(crate::llama_rt::urls()).chain(crate::voice::urls()) {
            assert!(known(&url).is_some_and(|h| h.len() == 64), "{url}");
            assert!(!url.contains("/latest/") && !url.contains("/resolve/main"), "{url}");
        }
        assert!(FILES.iter().enumerate().all(|(i, a)| FILES[i + 1..].iter().all(|b| a.0 != b.0)));
    }
}
