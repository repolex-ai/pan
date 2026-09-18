//! Enrichment records — the two-layer model (Rob, 2026-08-25).
//!
//! Bulk model output does not ride inside the image. Each enricher writes a
//! RECORD FILE beside the picture's other files; the image's XMP carries one
//! [`EnrichmentRef`] per file — model, path, item count. So:
//!
//! - the image stays light and readable in any viewer, and
//! - the image still knows, from its own bytes, exactly what exists for it and
//!   where. Nothing is left to filesystem convention (the failure that made
//!   Pool's masks silently unfindable: a missing file and a never-run detector
//!   looked identical).
//!
//! A record file is N-Quads (goodlux, 2026-09-18): the very quads the graph
//! holds for that run, one per line, every one in Pan's named graph
//! (`config::PAN_GRAPH`). It carries the image → reference edge, the
//! REFERENCE node (the same `<pan/Enrichment/id>` the image's XMP names)
//! linking each record with `pan:item`, and every record in full, each a
//! first-class node with its own assigned id and its own
//! `https://repolex.ai/pan/<Class>/<id>` IRI. The image links only to the
//! reference; records are reached through it (goodlux, 2026-09-16, option B
//! of the record-link question). Loading a file into the graph is therefore
//! just parsing it; there is no translation layer anywhere.

use anyhow::{anyhow, Context, Result};
use oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use oxigraph::model::{Literal, NamedNode, Quad};
use std::path::Path;

use crate::config::{now_local, pan_graph, PAN_MEDIA_NS, PAN_NS};

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// One enrichment record: a Region, Pose, Caption, Embedding or Depth.
///
/// `class` is the CONCRETE ontology class (`Region`) — it names both the
/// `rdf:type` and the `<Class>` segment of the record's IRI. `model` is
/// Pan's name for the model that produced it (the config's `name:`).
/// `fields` are `pan:` local names in a stable order; the writer never
/// invents a field, so what a producer supplies is exactly what lands.
#[derive(Debug, Clone)]
pub struct EnrichmentRecord {
    pub id: String,
    pub class: String,
    pub model: String,
    /// When pand wrote it — RFC3339, system local time (`pan:producedDate`).
    pub produced_date: String,
    pub fields: Vec<(String, String)>,
}

impl EnrichmentRecord {
    pub fn new(id: impl Into<String>, class: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            class: class.into(),
            model: model.into(),
            produced_date: now_local(),
            fields: Vec::new(),
        }
    }

    /// Add a field, skipping empties — an absent value must not become an
    /// empty-string fact (that is the "found nothing" / "never looked"
    /// collision in miniature).
    pub fn field(mut self, local: &str, value: impl AsRef<str>) -> Self {
        let v = value.as_ref();
        if !v.is_empty() {
            self.fields.push((local.to_string(), v.to_string()));
        }
        self
    }

    /// This record's full IRI.
    pub fn iri(&self) -> String {
        format!("{PAN_MEDIA_NS}{}/{}", self.class, self.id)
    }
}

/// A reference, written into the image's packet, to one enricher's record file.
#[derive(Debug, Clone)]
pub struct EnrichmentRef {
    pub id: String,
    /// Pan's name for the model (`pan:model`).
    pub model: String,
    /// Path of the record file, relative to the store's media root.
    pub path: String,
    /// `pan:count` — how many regions the file holds. Only a regionData
    /// reference (typed pan:RegionData) carries it (goodlux, 2026-09-16);
    /// caption, vector, pose and depth references carry none.
    pub count: Option<usize>,
    /// `pan:producedDate` — RFC3339, system local time.
    pub produced_date: String,
}

impl EnrichmentRef {
    pub fn new(model: &str, path: &str, count: Option<usize>) -> Self {
        Self {
            id: crate::gen_pan_id(),
            model: model.to_string(),
            path: path.to_string(),
            count,
            produced_date: now_local(),
        }
    }

    /// This reference's full IRI, `<pan/Enrichment/id>` — the node the
    /// record file's `pan:item` lines hang off and the node the image's XMP
    /// names.
    pub fn iri(&self) -> String {
        format!("{PAN_MEDIA_NS}Enrichment/{}", self.id)
    }
}

/// The quads a record file's records contribute to the graph: the reference
/// linking each record with `pan:item`, then each record in full. The file
/// is written from these same quads, so store and file cannot drift.
pub fn record_quads(ref_iri: &str, records: &[EnrichmentRecord]) -> Result<Vec<Quad>> {
    let reference =
        NamedNode::new(ref_iri).map_err(|e| anyhow!("bad reference IRI {ref_iri}: {e}"))?;
    let link = NamedNode::new(format!("{PAN_NS}item")).expect("pan:item");
    let rdf_type = NamedNode::new(RDF_TYPE).expect("rdf:type");
    let mut quads = Vec::with_capacity(records.len() * 6);

    for r in records {
        let subj = NamedNode::new(r.iri()).map_err(|e| anyhow!("bad record IRI: {e}"))?;
        quads.push(Quad::new(
            reference.clone(),
            link.clone(),
            subj.clone(),
            pan_graph(),
        ));
        quads.push(Quad::new(
            subj.clone(),
            rdf_type.clone(),
            NamedNode::new(format!("{PAN_NS}{}", r.class))
                .map_err(|e| anyhow!("bad class IRI: {e}"))?,
            pan_graph(),
        ));
        quads.push(self_id_quad(&subj)?);
        if !r.model.is_empty() {
            quads.push(pan_quad(&subj, "model", &r.model)?);
        }
        quads.push(pan_quad(&subj, "producedDate", &r.produced_date)?);
        for (local, value) in &r.fields {
            quads.push(pan_quad(&subj, local, value)?);
        }
    }
    Ok(quads)
}

/// The quads an [`EnrichmentRef`] contributes: the image's own index of what
/// exists for it and where.
pub fn ref_quads(image_iri: &str, ref_local: &str, r: &EnrichmentRef) -> Result<Vec<Quad>> {
    let image = NamedNode::new(image_iri).map_err(|e| anyhow!("bad image IRI {image_iri}: {e}"))?;
    let node = NamedNode::new(r.iri()).map_err(|e| anyhow!("bad enrichment IRI: {e}"))?;
    let rdf_type = NamedNode::new(RDF_TYPE).expect("rdf:type");
    let mut quads = vec![
        Quad::new(
            image,
            NamedNode::new(format!("{PAN_NS}{ref_local}"))
                .map_err(|e| anyhow!("bad ref predicate: {e}"))?,
            node.clone(),
            pan_graph(),
        ),
        Quad::new(
            node.clone(),
            rdf_type,
            // The segmentation reference is its own class, the only one
            // that counts (pan.ttl 0.3.6); every other reference is a plain
            // Enrichment.
            NamedNode::new(format!(
                "{PAN_NS}{}",
                if ref_local == "regionData" {
                    "RegionData"
                } else {
                    "Enrichment"
                }
            ))
            .expect("reference class IRI"),
            pan_graph(),
        ),
        self_id_quad(&node)?,
        pan_quad(&node, "model", &r.model)?,
        pan_quad(&node, "path", &r.path)?,
    ];
    if ref_local == "regionData" {
        if let Some(count) = r.count {
            quads.push(pan_quad(&node, "count", &count.to_string())?);
        }
    }
    quads.push(pan_quad(&node, "producedDate", &r.produced_date)?);
    Ok(quads)
}

/// Everything one stage run says, in the order the file holds it: the image
/// → reference edge and the reference's own facts, then the reference →
/// item links and the records. This is what goes into the graph AND what is
/// written to the record file.
pub fn run_quads(
    image_iri: &str,
    ref_local: &str,
    r: &EnrichmentRef,
    records: &[EnrichmentRecord],
) -> Result<Vec<Quad>> {
    let mut quads = ref_quads(image_iri, ref_local, r)?;
    quads.extend(record_quads(&r.iri(), records)?);
    Ok(quads)
}

/// `<node> pan:id <node>` — the identity, an IRI pointing at the Thing
/// itself. Spelled pan: in the graph exactly as in the file (goodlux,
/// 2026-09-17: every fact Pan writes is pan:); pan:id is the universal id by
/// owl:equivalentProperty in pan.ttl, so a git-lex or subtexture query still
/// finds it. Every Pan node carries one.
pub fn self_id_quad(node: &NamedNode) -> Result<Quad> {
    Ok(Quad::new(
        node.clone(),
        NamedNode::new(format!("{PAN_NS}id")).map_err(|e| anyhow!("pan:id IRI: {e}"))?,
        node.clone(),
        pan_graph(),
    ))
}

fn pan_quad(subject: &NamedNode, local: &str, value: &str) -> Result<Quad> {
    Ok(Quad::new(
        subject.clone(),
        NamedNode::new(format!("{PAN_NS}{local}"))
            .map_err(|e| anyhow!("bad predicate {local}: {e}"))?,
        Literal::new_simple_literal(value),
        pan_graph(),
    ))
}

/// Author a record file: the given quads as N-Quads, one per line, in the
/// order given, every line ending in Pan's graph name.
pub fn build_record_file(quads: &[Quad]) -> Result<String> {
    let mut w = RdfSerializer::from_format(RdfFormat::NQuads).for_writer(Vec::new());
    for q in quads {
        w.serialize_quad(q.as_ref()).context("serialize quad")?;
    }
    let bytes = w.finish().context("finish record file")?;
    String::from_utf8(bytes).context("record file is not UTF-8")
}

/// Read a record file back into quads — the proof that a file IS the graph
/// content, not a private format needing a translator.
pub fn read_record_file(path: &Path) -> Result<Vec<Quad>> {
    let raw = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mut out = Vec::new();
    for q in RdfParser::from_format(RdfFormat::NQuads).for_slice(&raw) {
        out.push(q.with_context(|| format!("parse {}", path.display()))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PAN_GRAPH;
    use oxigraph::model::{GraphName, Term};

    fn sample() -> Vec<EnrichmentRecord> {
        vec![EnrichmentRecord::new("x7q2mf", "Region", "sam3")
            .field("descriptor", "person")
            .field("polygon", "1,2;3,4")
            .field("bbox", "1,2,3,4")
            .field("score", "0.96")
            .field("maskPath", "")]
    }

    #[test]
    fn a_record_file_round_trips_through_the_nquads_parser_into_pan_graph() {
        let image = "https://repolex.ai/pan/Image/abcdefgh";
        let r = EnrichmentRef::new(
            "sam3",
            "image/enrichment/segment/2026/09/17/20260917-042527-abcdefgh.segment.sam3.nq",
            Some(1),
        );
        let quads = run_quads(image, "regionData", &r, &sample()).unwrap();
        let text = build_record_file(&quads).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("regions.nq");
        std::fs::write(&p, &text).unwrap();

        let back = read_record_file(&p).unwrap();
        assert_eq!(back, quads, "file and graph are the same quads, in order");
        assert!(
            back.iter()
                .all(|q| q.graph_name == GraphName::NamedNode(NamedNode::new(PAN_GRAPH).unwrap())),
            "every line is in Pan's graph"
        );
        let region_iri = "https://repolex.ai/pan/Region/x7q2mf";
        assert!(
            back.iter().any(|q| q.subject.to_string() == format!("<{}>", r.iri())
                && q.predicate.as_str() == format!("{PAN_NS}item")
                && matches!(&q.object, Term::NamedNode(n) if n.as_str() == region_iri)),
            "the reference links to the region by IRI with pan:item"
        );
        assert!(
            back.iter().any(|q| q.subject.to_string() == format!("<{region_iri}>")
                && q.predicate.as_str() == format!("{PAN_NS}descriptor")
                && q.object.to_string().contains("person")),
            "region carries its descriptor"
        );
        assert!(
            text.lines().all(|l| l.ends_with(&format!("<{PAN_GRAPH}> ."))),
            "one quad per line, graph name last: {text}"
        );
    }

    #[test]
    fn empty_fields_never_become_empty_facts() {
        // maskPath was supplied empty: it must be ABSENT, not "".
        let quads = record_quads("https://repolex.ai/pan/Enrichment/a", &sample()).unwrap();
        assert!(
            !quads
                .iter()
                .any(|q| q.predicate.as_str().ends_with("maskPath")),
            "empty field is omitted entirely"
        );
    }

    #[test]
    fn reference_quads_name_model_path_and_count() {
        let r = EnrichmentRef::new(
            "sam3",
            "image/enrichment/segment/2026/08/17/x.segment.sam3.nq",
            Some(15),
        );
        let quads = ref_quads("https://repolex.ai/pan/Image/k7m2p9x4", "regionData", &r).unwrap();
        let has = |local: &str, val: &str| {
            quads.iter().any(|q| {
                q.predicate.as_str() == format!("{PAN_NS}{local}")
                    && q.object.to_string().contains(val)
            })
        };
        assert!(has("path", "x.segment.sam3.nq"));
        assert!(has("count", "15"));
        assert!(has("model", "sam3"));
        assert!(
            quads
                .iter()
                .any(|q| q.predicate.as_str() == RDF_TYPE
                    && q.object.to_string().contains("RegionData")),
            "a regionData reference is typed pan:RegionData: {quads:?}"
        );
        assert!(quads.iter().all(|q| q.graph_name == pan_graph()));
    }

    /// A pose file is counted by reading it; its reference is a plain
    /// Enrichment with no count (goodlux, 2026-09-16).
    #[test]
    fn pose_reference_is_plain_and_carries_no_count() {
        let r = EnrichmentRef::new("rtmw-x-l", "image/enrichment/pose/2026/09/16/abc.pose.rtmw-x-l.nq", Some(2));
        let quads = ref_quads("https://repolex.ai/pan/Image/abcdefgh", "poseData", &r).unwrap();
        assert!(
            !quads
                .iter()
                .any(|q| q.predicate.as_str() == format!("{PAN_NS}count")),
            "{quads:?}"
        );
        assert!(
            quads.iter().any(|q| q.predicate.as_str() == RDF_TYPE
                && q.object.to_string().ends_with("Enrichment>")),
            "{quads:?}"
        );
    }

    /// A caption or vector reference names one file holding one answer;
    /// pan:count is written only for region references (goodlux,
    /// 2026-09-16), so it must be absent here.
    #[test]
    fn caption_reference_carries_no_count() {
        let r = EnrichmentRef::new("qwen3-8-27b", "image/enrichment/caption/2026/09/16/abc.caption.qwen3-8-27b.nq", None);
        let quads = ref_quads("https://repolex.ai/pan/Image/abcdefgh", "captionData", &r).unwrap();
        assert!(
            !quads
                .iter()
                .any(|q| q.predicate.as_str() == format!("{PAN_NS}count")),
            "caption reference must not carry pan:count: {quads:?}"
        );
        assert!(quads
            .iter()
            .any(|q| q.predicate.as_str() == format!("{PAN_NS}path")));
    }
}
