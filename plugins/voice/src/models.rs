//! What is downloaded: NVIDIA's speech program for this machine, and the model for the
//! language. Each was fixed when Servo was built.

use crate::download::{Artifact, Store};
use crate::recognizer::Recipe;
use crate::settings::Language;

const PROGRAM_RELEASE: &str = "https://github.com/NVIDIA/NeMo-Speech.cpp/releases/download/v0.4.0";

/// Everything one language needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kit {
    /// NVIDIA's program, which arrives as an archive.
    pub(crate) program: Artifact,
    pub(crate) model: Model,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) name: &'static str,
    pub(crate) license: &'static str,
    /// The page that describes it, for a person to read.
    pub(crate) page: &'static str,
    pub(crate) file: Artifact,
}

impl Kit {
    /// What `language` needs on this machine, or `None` when NVIDIA has no program for it.
    pub(crate) fn of(language: Language) -> Option<Self> {
        let program = program(std::env::consts::OS, std::env::consts::ARCH)?;
        Some(Self {
            program,
            model: model(language),
        })
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.program.bytes + self.model.file.bytes
    }

    pub(crate) fn files(&self) -> [Artifact; 2] {
        [self.program.clone(), self.model.file.clone()]
    }

    /// What to run, once the files are in `store`.
    pub(crate) fn recipe(&self, store: &Store, language: Language) -> Recipe {
        Recipe {
            program: store.path(&self.program).join("bin/nemo-speech"),
            model: store.path(&self.model.file),
            language: match language {
                Language::English => None,
                Language::Detected | Language::Locale(_) => Some(language.name().to_owned()),
            },
        }
    }
}

fn program(os: &str, arch: &str) -> Option<Artifact> {
    let (target, bytes, sha256) = match (os, arch) {
        ("macos", "aarch64") => (
            "macos-aarch64-metal",
            7_201_714,
            "0062fde374788ef9dd723154d8f07c4e208520678e8273adaf562d4682887a09",
        ),
        ("macos", "x86_64") => (
            "macos-x86_64-cpu",
            7_080_771,
            "5aec456bb39b9cc8a9d3ccd1d7af18bda4682b97446f19ff355281391c582859",
        ),
        ("linux", "aarch64") => (
            "linux-aarch64-cpu",
            8_215_281,
            "e8d6b3bf345ff29b2d635429782db5dc1fd47ff54161ec0b1014f9ec26ff7996",
        ),
        ("linux", "x86_64") => (
            "linux-x86_64-cpu",
            8_746_220,
            "1cb7836283671914dc3148dba30ddf56a213a02309db26441856643fa4e82739",
        ),
        _ => return None,
    };
    let folder = format!("nemo-speech-0.4.0-{target}");
    Some(Artifact {
        url: format!("{PROGRAM_RELEASE}/{folder}.tar.gz"),
        name: folder,
        bytes,
        sha256: sha256.to_owned(),
        archive: true,
    })
}

fn model(language: Language) -> Model {
    match language {
        Language::English => Model {
            name: "nemotron-speech-streaming-en-0.6b",
            license: "NVIDIA Open Model License",
            page: "https://huggingface.co/nvidia/nemotron-speech-streaming-en-0.6b",
            file: hosted(
                "nemotron-speech-streaming-en-0.6b",
                "ebe59e5a817142986528bbbee5dba8db7b38ed50",
                699_872_960,
                "d9a01898d2a611c8764e23a1c2f45e70bbd5a425dc4de93692ac951dd603812d",
            ),
        },
        Language::Detected | Language::Locale(_) => Model {
            name: "nemotron-3.5-asr-streaming-0.6b",
            license: "OpenMDW-1.1",
            page: "https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b",
            file: hosted(
                "nemotron-3.5-asr-streaming-0.6b",
                "1c8deaecc64b91f034d73e08dd8b64625eb3395d",
                741_548_352,
                "a5c435f294eea8f88ce68dd27b8c3bfea7f777cb2fbba04fcd30eaa555f429ae",
            ),
        },
    }
}

fn hosted(model: &str, revision: &str, bytes: u64, sha256: &str) -> Artifact {
    let name = format!("{model}.q8_0.gguf");
    Artifact {
        url: format!("https://huggingface.co/nvidia/{model}/resolve/{revision}/{name}"),
        name,
        bytes,
        sha256: sha256.to_owned(),
        archive: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_servo_ships_for_has_a_program() {
        for os in ["macos", "linux"] {
            for arch in ["aarch64", "x86_64"] {
                let program = program(os, arch).expect("a program");
                assert!(program.name.contains(&format!("{os}-{arch}")));
                assert!(program.url.ends_with(&format!("/{}.tar.gz", program.name)));
                assert_eq!(program.sha256.len(), 64);
            }
        }
        assert_eq!(program("freebsd", "x86_64"), None);
    }

    #[test]
    fn only_english_has_a_model_of_its_own() {
        let english = model(Language::English);
        let german = model(Language::Locale("de-DE"));
        assert_ne!(english, german);
        assert_eq!(german, model(Language::Detected));
        for model in [english, german] {
            assert!(model.file.url.starts_with("https://huggingface.co/nvidia/"));
            assert!(
                !model.file.url.contains("/main/"),
                "a revision that cannot change"
            );
        }
    }
}
