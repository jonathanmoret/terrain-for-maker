//! Le fichier projet : une archive zip qui contient une description en JSON
//! (dimensions, limites, points, droites, courbes et ondes) et les hauteurs brutes
//! de la couche sculptée.

use crate::elements::{Effect, Element, Layer, Origin};
use crate::heightfield::{Heightfield, MAX_SIDE_MM, MIN_SPACING_MM, samples_for};
use crate::limits::Limits;
use crate::terrain::Terrain;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const EXTENSION: &str = "terrain";
const FORMAT: &str = "terrain-for-maker";
/// La version 2 ajoute la couche d'éléments. Un projet qui n'en contient pas
/// reste lisible par la première version de l'application. La version 3 compte
/// l'atténuation des ondes par longueur d'onde, et non plus tous les 100 mm.
/// La version 4 ajoute les courbes de Bézier.
const VERSION: u32 = 4;
const MANIFEST: &str = "projet.json";
const HEIGHTS: &str = "hauteurs.f32";
/// Taille maximale de la description, au-delà du plus grand projet possible.
const MAX_MANIFEST_BYTES: u64 = 1 << 25;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("accès au fichier impossible : {0}")]
    Io(#[from] std::io::Error),
    #[error("ce fichier n'est pas un projet de terrain valide ({0})")]
    Invalid(String),
    #[error("ce projet vient d'une version plus récente de l'application (format {0})")]
    TooRecent(u32),
}

impl From<zip::result::ZipError> for ProjectError {
    fn from(e: zip::result::ZipError) -> Self {
        match e {
            zip::result::ZipError::Io(e) => Self::Io(e),
            _ => Self::Invalid("archive illisible".into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    cols: usize,
    rows: usize,
    spacing_mm: f32,
    base_mm: f32,
    #[serde(default)]
    limits: Option<Limits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layer: Option<Layer>,
}

/// La plus ancienne version qui lit ces éléments sans erreur.
fn version_for(layer: Option<&Layer>) -> u32 {
    let Some(layer) = layer else { return 1 };
    let any = |test: fn(&Element) -> bool| layer.elements.iter().any(test);
    if any(|e| matches!(e.origin, Origin::Bezier(_))) {
        VERSION
    } else if any(|e| matches!(&e.effect, Effect::Wave(w) if w.damping != 0.0)) {
        3
    } else {
        2
    }
}

pub struct Project {
    pub terrain: Terrain,
    /// Épaisseur de matière sous le point le plus bas.
    pub base_mm: f32,
}

impl Project {
    pub fn new(width_mm: f32, depth_mm: f32, spacing: f32) -> Self {
        Self {
            terrain: Terrain::flat(width_mm, depth_mm, spacing),
            base_mm: 3.0,
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        replace_file(path, |file| {
            let mut zip = ZipWriter::new(BufWriter::new(file));
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Zstd);
            let field = self.terrain.field();
            let layer = self.terrain.layer();
            let layer = (!layer.elements.is_empty()).then(|| layer.clone());
            let manifest = Manifest {
                format: FORMAT.into(),
                version: version_for(layer.as_ref()),
                cols: field.cols(),
                rows: field.rows(),
                spacing_mm: field.spacing(),
                base_mm: self.base_mm,
                limits: self.terrain.limits(),
                layer,
            };
            zip.start_file(MANIFEST, options)?;
            zip.write_all(&serde_json::to_vec_pretty(&manifest).map_err(std::io::Error::from)?)?;
            zip.start_file(HEIGHTS, options)?;
            for line in self.terrain.sculpt().chunks(field.cols()) {
                let bytes: Vec<u8> = line.iter().flat_map(|h| h.to_le_bytes()).collect();
                zip.write_all(&bytes)?;
            }
            zip.finish()?.flush()?;
            Ok(())
        })
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let invalid = |m: &str| ProjectError::Invalid(m.into());
        let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        let mut json = Vec::new();
        zip.by_name(MANIFEST)?
            .take(MAX_MANIFEST_BYTES)
            .read_to_end(&mut json)?;
        let m: Manifest =
            serde_json::from_slice(&json).map_err(|_| invalid("description illisible"))?;
        if m.format != FORMAT {
            return Err(invalid("format inconnu"));
        }
        if m.version > VERSION {
            return Err(ProjectError::TooRecent(m.version));
        }
        // Un fichier abîmé ne doit pas provoquer une allocation démesurée.
        let limit = samples_for(MAX_SIDE_MM, MIN_SPACING_MM);
        if !(2..=limit).contains(&m.cols)
            || !(2..=limit).contains(&m.rows)
            || !(m.spacing_mm.is_finite() && m.spacing_mm > 0.0)
            || !(m.base_mm.is_finite() && m.base_mm > 0.0)
            || m.limits.is_some_and(|l| !l.is_valid())
        {
            return Err(invalid("dimensions hors limites"));
        }
        let mut layer = m.layer.unwrap_or_default();
        if !layer.is_valid() {
            return Err(invalid("points illisibles"));
        }
        if m.version < 3 {
            for element in &mut layer.elements {
                if let Effect::Wave(wave) = &mut element.effect {
                    *wave = wave.with_damping_per_100mm(wave.damping);
                }
            }
        }
        let expected = m.cols * m.rows * 4;
        let mut bytes = Vec::with_capacity(expected);
        zip.by_name(HEIGHTS)?
            .take(expected as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != expected {
            return Err(invalid("hauteurs incomplètes"));
        }
        let data: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if !data.iter().all(|h| h.is_finite()) {
            return Err(invalid("hauteurs illisibles"));
        }
        Ok(Self {
            terrain: Terrain::new(
                Heightfield::from_data(m.cols, m.rows, m.spacing_mm, data),
                layer,
                m.limits,
            ),
            base_mm: m.base_mm,
        })
    }
}

/// Écrit à côté puis remplace le fichier d'un coup : une panne en cours
/// d'écriture ne détruit pas la version précédente.
pub fn replace_file<E: From<std::io::Error>>(
    path: &Path,
    write: impl FnOnce(&File) -> Result<(), E>,
) -> Result<(), E> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temporary: PathBuf = path.with_file_name(name);
    let result = File::create(&temporary)
        .map_err(E::from)
        .and_then(|file| {
            write(&file)?;
            Ok(file.sync_all()?)
        })
        .and_then(|()| Ok(std::fs::rename(&temporary, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bezier::{Bezier, Node};
    use crate::elements::{Bump, Combine, Curve, MAX_ELEMENTS, MAX_NODES, Wave};
    use glam::Vec2;

    fn sample(elements: Vec<Element>) -> Project {
        let (cols, rows) = (151, 101);
        let data = (0..cols * rows)
            .map(|i| (i as f32 * 0.01).sin() * 8.0)
            .collect();
        let layer = Layer {
            elements,
            combine: Combine::Strongest,
        };
        let limits = Limits {
            min_mm: -8.5,
            max_mm: 9.0,
        };
        Project {
            terrain: Terrain::new(
                Heightfield::from_data(cols, rows, 0.7, data),
                layer,
                Some(limits),
            ),
            base_mm: 4.5,
        }
    }

    fn elements() -> Vec<Element> {
        vec![
            Element {
                origin: Origin::Point([12.5, 30.0]),
                effect: Effect::Bump(Bump {
                    curve: Curve::Custom([1.0, 0.4, 0.6, 0.1]),
                    ..Default::default()
                }),
            },
            Element {
                origin: Origin::line(Vec2::new(5.0, 5.0), Vec2::new(60.0, 41.0)),
                effect: Effect::Wave(Wave {
                    damping: -0.3,
                    reach_mm: Some(35.0),
                    ..Default::default()
                }),
            },
            curve(3),
        ]
    }

    fn curve(count: usize) -> Element {
        let node = |i| Node {
            at: [100.0 / (i + 3) as f32, -10.123_456],
            before: [-1.234_567_8, 7.654_321],
            after: [1.234_567_8, -7.654_321],
        };
        Element {
            origin: Origin::Bezier(Bezier {
                nodes: (0..count).map(node).collect(),
                closed: true,
            }),
            effect: Effect::Bump(Bump::default()),
        }
    }

    #[test]
    fn the_largest_layer_fits_in_the_description() {
        let mut elements = vec![elements()[1].clone(); MAX_ELEMENTS - 1];
        elements.push(curve(MAX_NODES));
        let manifest = Manifest {
            format: FORMAT.into(),
            version: VERSION,
            cols: 2,
            rows: 2,
            spacing_mm: 1.0,
            base_mm: 3.0,
            limits: None,
            layer: Some(Layer {
                elements,
                combine: Combine::Add,
            }),
        };
        assert!(manifest.layer.as_ref().unwrap().is_valid());
        let json = serde_json::to_vec_pretty(&manifest).unwrap();
        // Une marge pour des nombres plus longs.
        assert!(
            (json.len() as u64) < MAX_MANIFEST_BYTES / 2,
            "{}",
            json.len()
        );
    }

    #[test]
    fn a_project_survives_saving_and_loading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("île d'essai.terrain");
        let p = sample(elements());
        p.save(&path).unwrap();
        p.save(&path).unwrap(); // Le remplacement d'un fichier existant marche.
        let q = Project::load(&path).unwrap();
        let field = q.terrain.field();
        assert_eq!(p.terrain.sculpt(), q.terrain.sculpt());
        assert_eq!(p.terrain.layer(), q.terrain.layer());
        assert_eq!(p.terrain.field().data(), field.data());
        assert_eq!((field.cols(), field.rows()), (151, 101));
        assert_eq!((field.spacing(), q.base_mm), (0.7, 4.5));
        assert_eq!(p.terrain.limits(), q.terrain.limits());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_projects_with_elements_need_the_new_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        for (elements, version) in [
            (Vec::new(), 1),
            (elements()[..1].to_vec(), 2),
            (elements()[..2].to_vec(), 3),
            (elements(), 4),
        ] {
            sample(elements).save(&path).unwrap();
            let mut zip = ZipArchive::new(File::open(&path).unwrap()).unwrap();
            let json: serde_json::Value =
                serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
            assert_eq!(json["version"], version);
        }
    }

    #[test]
    fn an_old_wave_keeps_its_shape() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        let p = sample(elements());
        p.save(&path).unwrap();
        // Le même fichier, tel que l'ancienne version l'aurait écrit.
        let mut zip = ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let mut json = String::new();
        let mut heights = Vec::new();
        zip.by_name(MANIFEST)
            .unwrap()
            .read_to_string(&mut json)
            .unwrap();
        zip.by_name(HEIGHTS)
            .unwrap()
            .read_to_end(&mut heights)
            .unwrap();
        let old = json.replace("\"version\": 4", "\"version\": 2");
        assert_ne!(old, json);
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default();
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(old.as_bytes()).unwrap();
        zip.start_file(HEIGHTS, options).unwrap();
        zip.write_all(&heights).unwrap();
        zip.finish().unwrap();
        let q = Project::load(&path).unwrap();
        let Effect::Wave(wave) = q.terrain.layer().elements[1].effect else {
            panic!("onde perdue");
        };
        // 30 % de plus tous les 100 mm, soit moins à chaque onde de 20 mm.
        assert!((wave.damping - (1.0 - 1.3f32.powf(0.2))).abs() < 1e-6);
    }

    #[test]
    fn a_failed_save_keeps_the_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        std::fs::write(&path, b"avant").unwrap();
        let r: Result<(), std::io::Error> =
            replace_file(&path, |_| Err(std::io::Error::other("disque plein")));
        assert!(r.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"avant");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn damaged_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        sample(elements()).save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(Project::load(&path).is_err());
        std::fs::write(&path, b"bonjour").unwrap();
        assert!(matches!(
            Project::load(&path),
            Err(ProjectError::Invalid(_))
        ));
        assert!(matches!(
            Project::load(&dir.path().join("absent")),
            Err(ProjectError::Io(_))
        ));
    }

    fn with_manifest(json: &str) -> Result<Project, ProjectError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        zip.start_file(
            MANIFEST,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(json.as_bytes()).unwrap();
        zip.finish().unwrap();
        Project::load(&path)
    }

    #[test]
    fn a_project_from_version_1_0_still_opens() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/exemple.terrain");
        let field = Project::load(Path::new(path)).unwrap().terrain;
        let field = field.field();
        assert_eq!((field.cols(), field.rows()), (201, 201));
        let (low, high) = field.min_max();
        assert!(high - low > 10.0);
    }

    #[test]
    fn a_project_from_before_the_limits_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.terrain");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(
            br#"{"format":"terrain-for-maker","version":1,"cols":2,"rows":2,"spacing_mm":1.0,"base_mm":3.0}"#,
        )
        .unwrap();
        zip.start_file(HEIGHTS, options).unwrap();
        zip.write_all(&[0; 16]).unwrap();
        zip.finish().unwrap();
        assert_eq!(Project::load(&path).unwrap().terrain.limits(), None);
    }

    #[test]
    fn newer_or_oversized_projects_are_refused() {
        let json = |version: u32, cols: usize| {
            format!(
                r#"{{"format":"terrain-for-maker","version":{version},"cols":{cols},"rows":10,"spacing_mm":1.0,"base_mm":3.0}}"#
            )
        };
        assert!(matches!(
            with_manifest(&json(VERSION + 1, 10)),
            Err(ProjectError::TooRecent(_))
        ));
        assert!(matches!(
            with_manifest(&json(1, 9_000_000)),
            Err(ProjectError::Invalid(_))
        ));
    }
}
