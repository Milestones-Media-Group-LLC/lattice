//! Integration tests for `lattice-lang-html`.

use lattice_core::{validate_provenance, Confidence, EdgeKind, FileExtractor, FileInput, NodeKind};
use lattice_lang_html::*;

#[test]
fn html_extractor_parses_document_assets_custom_elements_and_headings() {
    let src = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <title>Lattice   Explorer</title>
  <link rel="stylesheet" href="./styles/app.css?v=2#main">
  <link rel="icon" href="./favicon.svg">
  <link rel="stylesheet" href="https://cdn.example.com/reset.css">
  <script type="module" src="../shared/main.js"></script>
</head>
<body>
  <section id="hero">
<h1><span>Architecture</span> Overview</h1>
<lattice-canvas></lattice-canvas>
<img src="./assets/banner.png">
<a href="#hero">Jump</a>
<a href="https://example.org/docs">External</a>
  </section>
</body>
</html>
"##;

    let input = FileInput {
        rel_path: "web/index.html",
        content_hash: "h1",
        bytes: src.as_bytes(),
    };
    let ext = HtmlExtractor.extract(&input).unwrap();
    assert_eq!(ext.language, "html");
    assert_eq!(ext.extractor_id, HtmlExtractor::ID);
    assert!(HtmlExtractor.matches("web/index.html"));
    assert!(HtmlExtractor.matches("pages/about.htm"));
    assert!(HtmlExtractor.matches("docs/assets/mark.svg"));
    assert!(!HtmlExtractor.matches("styles/app.css"));

    assert!(ext
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Heading && n.label == "Lattice Explorer"));
    assert!(ext
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Heading && n.label == "Architecture Overview"));
    let hero = ext
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Module && n.label == "hero")
        .expect("hero id module node");
    assert_eq!(hero.signature.as_deref(), Some("<section id=\"hero\">"));

    assert!(ext
        .pending_refs
        .iter()
        .any(|r| { r.target_name == "./styles/app.css" && r.relation == EdgeKind::Imports }));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| { r.target_name == "./favicon.svg" && r.relation == EdgeKind::References }));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| { r.target_name == "../shared/main.js" && r.relation == EdgeKind::Imports }));
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == hero.id
            && r.target_name == "lattice-canvas"
            && r.relation == EdgeKind::References
    }));
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == hero.id
            && r.target_name == "./assets/banner.png"
            && r.relation == EdgeKind::References
    }));

    // External and fragment-only links are never emitted.
    assert!(!ext
        .pending_refs
        .iter()
        .any(|r| r.target_name.contains("example.com") || r.target_name.starts_with('#')));

    for edge in &ext.edges {
        assert_eq!(edge.confidence, Confidence::Extracted);
        validate_provenance(edge).unwrap();
    }

    let again = HtmlExtractor.extract(&input).unwrap();
    assert_eq!(ext.nodes, again.nodes);
    assert_eq!(ext.edges, again.edges);
    assert_eq!(ext.pending_refs, again.pending_refs);
}

#[test]
fn html_extractor_handles_svg_elements_and_ignores_fragment_urls() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
  <g id="pipeline-layer">
<use href="#mark-clip"/>
<use xlink:href="./icons.svg#arrow"/>
  </g>
</svg>
"##;
    let input = FileInput {
        rel_path: "docs/assets/demo.svg",
        content_hash: "svg1",
        bytes: svg.as_bytes(),
    };
    let ext = HtmlExtractor.extract(&input).unwrap();
    assert!(ext
        .nodes
        .iter()
        .any(|n| n.kind == NodeKind::Module && n.label == "pipeline-layer"));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.target_name == "./icons.svg" && r.relation == EdgeKind::References));
    assert!(!ext
        .pending_refs
        .iter()
        .any(|r| r.target_name.contains("mark-clip")));
    for edge in &ext.edges {
        validate_provenance(edge).unwrap();
    }
}

#[test]
fn html_package_descriptor_is_self_contained() {
    use lattice_core::LanguagePackage;
    assert_eq!(HtmlLanguagePackage.language(), "html");
    assert_eq!(HtmlLanguagePackage.extractors().len(), 1);
}
