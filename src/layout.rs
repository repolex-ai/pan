//! Pan on-disk layout — the SINGLE authority for where every file lives.
//!
//! Follows the stack-wide `_ignore/` pocket law (goodlux, 2026-08-05): in a
//! tool's dotdir, `_ignore/` is machine-local and gitignored; everything else
//! is committed. git-lex already manages the `.pan/_ignore/` gitignore entry.
//!
//! ```text
//! <root>/                          soul repo: <repo>/.pan   bare store: the dir itself
//!   pan.yml                        committable config (optional)
//!   imagesets/<id>.nq              one file per curated set; committed, the graph is rebuilt from them
//!   _ignore/                       machine-local pocket
//!     oxigraph/                    the graph — always here, never relocated
//!     hnsw/<model name>/           vector index per embedding model — always here
//!     media/                       DEFAULT media root; may live elsewhere (below)
//!
//! <media root>/                    default <root>/_ignore/media; when pand is
//!   │                              configured with a media volume it is
//!   │                              <volume>/<store id>/pan instead — big media
//!   │                              off the system drive while the graph stays
//!   │                              put; the soul's folder first, Pan's room
//!   │                              inside it (goodlux, 2026-09-05)
//!   └── <kind>/                    image | video | audio — the media type first
//!       ├── img/                   PIXELS: the pictures themselves and their renditions
//!       │   ├── original/YYYY/MM/DD/<stem>.<ext>       what arrived, when it was not PNG; kept, never read again
//!       │   ├── source/YYYY/MM/DD/<stem>.png           THE image: always PNG, XMP inside, what every stage reads
//!       │   ├── jpg/YYYY/MM/DD/<stem>_<longEdge>.jpg   derived JPEG renditions; the thumbnail is _512
//!       │   └── upscale/YYYY/MM/DD/<stem>_<longEdge>.png upscaled renditions, PNG like the source; reserved
//!       └── enrichment/            MODEL OUTPUT: what the stages said about the picture
//!           └── <stage>/YYYY/MM/DD/<stem>.<stage>.<model name>.<ext>
//!               caption   .nq record
//!               segment   .nq record, .json the server's whole answer
//!               pose      .nq record, .png the skeleton overlay
//!               depth     .nq record, .png the depth map, .json the server's answer
//!               embed     .nq record, .npy the vector, .json the server's answer
//! ```
//!
//! THE NAMING RULE (goodlux, 2026-09-18). Every file a stage writes is named
//! `<stem>.<stage>.<model name>.<ext>`, where `<stem>` is the SOURCE FILE'S
//! NAME without its extension (`20260917-042527-hembnsjs`), `<stage>` is one
//! of the five stage words, and `<model name>` is Pan's standard name for the
//! model from the config (`name:` in the model block — lowercase letters,
//! digits and dashes, never the id the server answers to). So a file found
//! anywhere says which picture it belongs to, which stage made it and which
//! model ran, and two models' captions for one image never collide. The
//! stage folders exist so one glob finds every record of one kind; the
//! `<stage>` in the name is what survives a file being moved.
//!
//! Pixels under `img/`, model output under `enrichment/`. A derived size is
//! named by its long edge in the file name (`_512`, `_2048`), never by a role
//! word in a folder — roles drift, a number does not. `_<edge>_sq` is
//! reserved for a square crop, when a grid needs one.
//!
//! Every `pan:mediaPath` / `pan:path` in the graph is relative to the media
//! root, and the media root itself is a fact on the store's `pan:Store` node
//! (`pan:mediaRoot`) — a reader never derives it from convention.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// The five stage words, exactly as they appear in a folder name, in a file
/// name and as a `models:` key in pand's config. Nothing else is a stage.
pub const STAGES: [&str; 5] = ["caption", "segment", "pose", "depth", "embed"];

/// Is `s` one of the five stage words?
pub fn is_stage(s: &str) -> bool {
    STAGES.contains(&s)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PanLayout {
    /// The store home (`<repo>/.pan` or the bare directory).
    pub root: PathBuf,
    /// `<root>/_ignore` — the machine-local pocket.
    pub pocket: PathBuf,
    /// `<pocket>/oxigraph`. Never relocated.
    pub oxigraph_root: PathBuf,
    /// `<pocket>/hnsw`. Never relocated.
    pub hnsw_root: PathBuf,
    /// Where media and every derived file live. `<pocket>/media` by default;
    /// `<volume>/<store id>/pan` when a media volume is configured.
    pub media_root: PathBuf,
}

impl PanLayout {
    pub const POCKET: &'static str = "_ignore";
    pub const OXIGRAPH_SUBDIR: &'static str = "oxigraph";
    pub const HNSW_SUBDIR: &'static str = "hnsw";
    pub const MEDIA_SUBDIR: &'static str = "media";
    /// `<kind>/img/` — the pictures and their renditions.
    pub const IMG_SUBDIR: &'static str = "img";
    /// `<kind>/enrichment/` — what the stages said about the pictures.
    pub const ENRICHMENT_SUBDIR: &'static str = "enrichment";
    pub const ORIGINAL_SUBDIR: &'static str = "original";
    pub const SOURCE_SUBDIR: &'static str = "source";
    pub const JPG_SUBDIR: &'static str = "jpg";
    /// `<kind>/img/upscale/` — upscaled renditions, PNG like the source.
    pub const UPSCALE_SUBDIR: &'static str = "upscale";
    /// The extension of every record file: N-Quads, one fact per line, the
    /// graph name in the fourth column (goodlux, 2026-09-18).
    pub const RECORD_EXT: &'static str = "nq";

    /// The top folder for a media type: `image`, `video`, `audio` — from the
    /// media type's major part; anything else lands under `other`.
    pub fn media_kind(media_type: &str) -> &'static str {
        match media_type.split('/').next().unwrap_or("") {
            "image" => "image",
            "video" => "video",
            "audio" => "audio",
            _ => "other",
        }
    }

    /// The media kind a stored path belongs to: its first segment.
    pub fn kind_of_path(rel: &str) -> &str {
        rel.split('/').next().unwrap_or("other")
    }

    /// `<media_kind>/img/<sub>/<tail>` — a picture or a rendition of one.
    pub fn img_rel_path(media_kind: &str, sub: &str, tail: &str) -> String {
        format!("{media_kind}/{}/{sub}/{tail}", Self::IMG_SUBDIR)
    }

    /// Resolve every root. `media_root_override` is the fully-resolved media
    /// root pand computed from its config (volume + store id); `None` = the
    /// pocket default.
    pub fn resolve(root: &Path, media_root_override: Option<&Path>) -> Self {
        let pocket = root.join(Self::POCKET);
        let media_root = match media_root_override {
            Some(p) if p.is_absolute() => p.to_path_buf(),
            Some(p) => root.join(p),
            None => pocket.join(Self::MEDIA_SUBDIR),
        };
        PanLayout {
            root: root.to_path_buf(),
            oxigraph_root: pocket.join(Self::OXIGRAPH_SUBDIR),
            hnsw_root: pocket.join(Self::HNSW_SUBDIR),
            pocket,
            media_root,
        }
    }

    /// The file stem: the date and time plus the pan id, never a content hash
    /// (goodlux, 2026-09-04): `YYYYMMDD-HHMMSS-<id>`, the time being
    /// `pan:createdDate` in system local time, as every Pan date. It is the
    /// source file's name without its extension, and every file a stage
    /// writes for the picture starts with it.
    /// Readers never parse it back — `pan:mediaPath` in the graph is the path.
    pub fn file_stem(created_date: &str, id: &str) -> String {
        // created_date is RFC 3339 with offset: 2026-09-04T03:49:53-07:00
        let digits: String = created_date
            .chars()
            .take(19)
            .filter(|c| c.is_ascii_digit())
            .collect();
        let (d, t) = digits.split_at(digits.len().min(8));
        format!("{d}-{t}-{id}")
    }

    /// The `YYYY/MM/DD` folder a created date lands in.
    pub fn shard(created_date: &str) -> String {
        created_date
            .get(0..10)
            .unwrap_or("0000-00-00")
            .replace('-', "/")
    }

    /// Media-root-relative path of the media bytes Pan works from:
    /// `<kind>/img/source/YYYY/MM/DD/YYYYMMDD-HHMMSS-<id>.<ext>`. For images
    /// `ext` is always `png`; other kinds keep their own extension.
    pub fn media_rel_path(media_kind: &str, shard: &str, stem: &str, ext: &str) -> String {
        Self::img_rel_path(
            media_kind,
            Self::SOURCE_SUBDIR,
            &format!("{shard}/{stem}.{ext}"),
        )
    }

    /// Media-root-relative path of the bytes as they arrived, when they were
    /// not already the source format: `<kind>/img/original/YYYY/MM/DD/<stem>.<ext>`.
    /// Kept for the record; nothing reads it again.
    pub fn original_rel_path(media_kind: &str, shard: &str, stem: &str, ext: &str) -> String {
        Self::img_rel_path(
            media_kind,
            Self::ORIGINAL_SUBDIR,
            &format!("{shard}/{stem}.{ext}"),
        )
    }

    /// Media-root-relative path of a derived JPEG rendition, named by its long
    /// edge: `<kind>/img/jpg/YYYY/MM/DD/<stem>_<longEdge>.jpg`.
    pub fn jpg_rel_path(media_kind: &str, shard: &str, stem: &str, long_edge: u32) -> String {
        Self::img_rel_path(
            media_kind,
            Self::JPG_SUBDIR,
            &format!("{shard}/{stem}_{long_edge}.jpg"),
        )
    }

    /// Media-root-relative path of an upscaled rendition, named by its long
    /// edge and kept as PNG like the source:
    /// `<kind>/img/upscale/YYYY/MM/DD/<stem>_<longEdge>.png`. The place is
    /// reserved (goodlux, 2026-09-16); no stage writes here yet.
    pub fn upscale_rel_path(media_kind: &str, shard: &str, stem: &str, long_edge: u32) -> String {
        Self::img_rel_path(
            media_kind,
            Self::UPSCALE_SUBDIR,
            &format!("{shard}/{stem}_{long_edge}.png"),
        )
    }

    /// The thumbnail is the `long_edge` JPEG rendition; no folder of its own.
    pub fn thumbnail_rel_path(media_kind: &str, shard: &str, stem: &str, long_edge: u32) -> String {
        Self::jpg_rel_path(media_kind, shard, stem, long_edge)
    }

    /// Media-root-relative path of ANY file a stage writes about a picture:
    /// `<kind>/enrichment/<stage>/YYYY/MM/DD/<stem>.<stage>.<model name>.<ext>`.
    /// The record is `ext = "nq"`; the overlay, map, vector and raw answer
    /// sit beside it with their own extension. `stage` must be one of
    /// [`STAGES`] and `model_name` the config's `name:` — both are checked
    /// by the config loader, never here.
    pub fn enrichment_rel_path(
        media_kind: &str,
        stage: &str,
        shard: &str,
        stem: &str,
        model_name: &str,
        ext: &str,
    ) -> String {
        format!(
            "{media_kind}/{}/{stage}/{shard}/{stem}.{stage}.{model_name}.{ext}",
            Self::ENRICHMENT_SUBDIR
        )
    }

    /// The record file for one stage run: the `.nq` beside which everything
    /// else the run produced is written.
    pub fn record_rel_path(
        media_kind: &str,
        stage: &str,
        shard: &str,
        stem: &str,
        model_name: &str,
    ) -> String {
        Self::enrichment_rel_path(media_kind, stage, shard, stem, model_name, Self::RECORD_EXT)
    }

    /// `<media root>/<kind>/enrichment/<stage>` — where one stage's files
    /// for one media kind live, every day under it.
    pub fn stage_root(&self, media_kind: &str, stage: &str) -> PathBuf {
        self.media_root
            .join(media_kind)
            .join(Self::ENRICHMENT_SUBDIR)
            .join(stage)
    }

    /// Absolute path for a media-root-relative path.
    pub fn abs(&self, rel: &str) -> PathBuf {
        self.media_root.join(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_defaults_into_the_pocket() {
        let l = PanLayout::resolve(Path::new("/soul/.pan"), None);
        assert_eq!(l.pocket, PathBuf::from("/soul/.pan/_ignore"));
        assert_eq!(
            l.oxigraph_root,
            PathBuf::from("/soul/.pan/_ignore/oxigraph")
        );
        assert_eq!(l.hnsw_root, PathBuf::from("/soul/.pan/_ignore/hnsw"));
        assert_eq!(l.media_root, PathBuf::from("/soul/.pan/_ignore/media"));
    }

    #[test]
    fn media_root_override_relocates_media_but_not_the_graph() {
        let l = PanLayout::resolve(
            Path::new("/soul/.pan"),
            Some(Path::new("/Volumes/f00/_pan/700c5b/pan")),
        );
        assert_eq!(
            l.oxigraph_root,
            PathBuf::from("/soul/.pan/_ignore/oxigraph")
        );
        assert_eq!(l.media_root, PathBuf::from("/Volumes/f00/_pan/700c5b/pan"));
        assert_eq!(
            l.abs("image/img/source/2026/09/04/x.png"),
            PathBuf::from("/Volumes/f00/_pan/700c5b/pan/image/img/source/2026/09/04/x.png")
        );
        assert_eq!(
            l.stage_root("image", "segment"),
            PathBuf::from("/Volumes/f00/_pan/700c5b/pan/image/enrichment/segment")
        );
    }

    #[test]
    fn pixels_under_img() {
        let stem = PanLayout::file_stem("2026-09-04T03:49:53-07:00", "k7m2p9x4");
        assert_eq!(
            stem, "20260904-034953-k7m2p9x4",
            "date, time, pan id, local time"
        );
        assert_eq!(PanLayout::shard("2026-09-04T03:49:53-07:00"), "2026/09/04");
        assert_eq!(
            PanLayout::media_rel_path("image", "2026/09/04", &stem, "png"),
            "image/img/source/2026/09/04/20260904-034953-k7m2p9x4.png"
        );
        assert_eq!(
            PanLayout::original_rel_path("image", "2026/09/04", &stem, "jpg"),
            "image/img/original/2026/09/04/20260904-034953-k7m2p9x4.jpg"
        );
        assert_eq!(
            PanLayout::thumbnail_rel_path("image", "2026/09/04", &stem, 512),
            "image/img/jpg/2026/09/04/20260904-034953-k7m2p9x4_512.jpg"
        );
        assert_eq!(
            PanLayout::jpg_rel_path("image", "2026/09/04", &stem, 2048),
            "image/img/jpg/2026/09/04/20260904-034953-k7m2p9x4_2048.jpg"
        );
        assert_eq!(
            PanLayout::upscale_rel_path("image", "2026/09/04", &stem, 4096),
            "image/img/upscale/2026/09/04/20260904-034953-k7m2p9x4_4096.png",
            "an upscale is PNG, beside jpg/, named by its long edge"
        );
        assert_eq!(PanLayout::media_kind("video/mp4"), "video");
    }

    /// The naming rule, one line per stage (goodlux, 2026-09-18): the source
    /// file's name, the stage, Pan's model name, the extension — and the
    /// same shape for the record and for what sits beside it.
    #[test]
    fn every_stage_file_is_stem_stage_model_ext_under_enrichment() {
        let stem = "20260917-042527-hembnsjs";
        let d = "2026/09/17";
        assert_eq!(
            PanLayout::record_rel_path("image", "caption", d, stem, "qwen3-8-27b"),
            "image/enrichment/caption/2026/09/17/20260917-042527-hembnsjs.caption.qwen3-8-27b.nq"
        );
        assert_eq!(
            PanLayout::record_rel_path("image", "segment", d, stem, "sam3"),
            "image/enrichment/segment/2026/09/17/20260917-042527-hembnsjs.segment.sam3.nq"
        );
        assert_eq!(
            PanLayout::enrichment_rel_path("image", "segment", d, stem, "sam3", "json"),
            "image/enrichment/segment/2026/09/17/20260917-042527-hembnsjs.segment.sam3.json"
        );
        assert_eq!(
            PanLayout::record_rel_path("image", "pose", d, stem, "rtmw-x-l"),
            "image/enrichment/pose/2026/09/17/20260917-042527-hembnsjs.pose.rtmw-x-l.nq"
        );
        assert_eq!(
            PanLayout::enrichment_rel_path("image", "pose", d, stem, "rtmw-x-l", "png"),
            "image/enrichment/pose/2026/09/17/20260917-042527-hembnsjs.pose.rtmw-x-l.png"
        );
        assert_eq!(
            PanLayout::record_rel_path("image", "depth", d, stem, "depth-anything-v2-base"),
            "image/enrichment/depth/2026/09/17/20260917-042527-hembnsjs.depth.depth-anything-v2-base.nq"
        );
        assert_eq!(
            PanLayout::enrichment_rel_path("image", "depth", d, stem, "depth-anything-v2-base", "png"),
            "image/enrichment/depth/2026/09/17/20260917-042527-hembnsjs.depth.depth-anything-v2-base.png"
        );
        assert_eq!(
            PanLayout::record_rel_path("image", "embed", d, stem, "qwen3-vl-embedding-2b"),
            "image/enrichment/embed/2026/09/17/20260917-042527-hembnsjs.embed.qwen3-vl-embedding-2b.nq"
        );
        assert_eq!(
            PanLayout::enrichment_rel_path("image", "embed", d, stem, "qwen3-vl-embedding-2b", "npy"),
            "image/enrichment/embed/2026/09/17/20260917-042527-hembnsjs.embed.qwen3-vl-embedding-2b.npy"
        );
        for s in STAGES {
            assert!(is_stage(s));
        }
        assert!(!is_stage("sam3"), "the old folder word is not a stage");
        assert!(!is_stage("vectors"));
    }
}
