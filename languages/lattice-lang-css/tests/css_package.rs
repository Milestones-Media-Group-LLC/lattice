//! Integration tests for `lattice-lang-css`.

use lattice_core::{validate_provenance, Confidence, EdgeKind, FileExtractor, FileInput, NodeKind};
use lattice_lang_css::*;

#[test]
fn css_extractor_parses_imports_tokens_rules_layers_keyframes_and_urls() {
    let src = r#"
@import "./tokens.css?v=1";
@import url("../shared/reset.css");
@import url("https://fonts.example.com/css2");

@layer components {
  :root {
--surface-base: #0b1020;
--surface-card: var(--surface-base);
  }

  .card {
background: var(--surface-card, #111827);
background-image: url("./grain.png");
src: url(./font.woff2);
mask-image: url("data:image/svg+xml;utf8,<svg></svg>");
  }
}

@media (min-width: 768px) {
  .card {
box-shadow: 0 0 0 var(--surface-base);
  }
}

@keyframes pulse {
  from {
opacity: var(--pulse-min);
  }
  to {
opacity: 1;
  }
}
"#;

    let input = FileInput {
        rel_path: "web/styles/app.css",
        content_hash: "c1",
        bytes: src.as_bytes(),
    };
    let ext = CssExtractor.extract(&input).unwrap();
    assert_eq!(ext.language, "css");
    assert_eq!(ext.extractor_id, CssExtractor::ID);
    assert!(CssExtractor.matches("web/styles/app.css"));
    assert!(!CssExtractor.matches("web/index.html"));

    // Imports (string + url()) while ignoring external URL
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.target_name == "./tokens.css" && r.relation == EdgeKind::Imports));
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.target_name == "../shared/reset.css" && r.relation == EdgeKind::Imports));
    assert!(!ext
        .pending_refs
        .iter()
        .any(|r| r.target_name.contains("fonts.example.com")));
    // Note: @import statements do NOT also emit References.
    assert!(!ext
        .pending_refs
        .iter()
        .any(|r| r.target_name == "./tokens.css" && r.relation == EdgeKind::References));

    // @layer and @keyframes symbols
    assert!(ext.nodes.iter().any(|n| {
        n.kind == NodeKind::Module
            && n.label == "components"
            && n.signature.as_deref() == Some("@layer")
    }));
    let kf = ext
        .nodes
        .iter()
        .find(|n| {
            n.kind == NodeKind::Module
                && n.label == "pulse"
                && n.signature.as_deref() == Some("@keyframes")
        })
        .expect("@keyframes pulse node");

    // Token definitions and alias chain (--surface-card -> --surface-base)
    let card_tok = ext
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::ConfigKey && n.label == "--surface-card")
        .expect("--surface-card token node");
    assert_eq!(card_tok.signature.as_deref(), Some("var(--surface-base)"));
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == card_tok.id
            && r.target_name == "--surface-base"
            && r.relation == EdgeKind::References
    }));

    // Rule selector + var() + url() asset ref (ignoring data: URL)
    let card_rule = ext
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Class && n.label == ".card")
        .expect(".card rule node");
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == card_rule.id
            && r.target_name == "--surface-card"
            && r.relation == EdgeKind::References
    }));
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == card_rule.id
            && r.target_name == "./grain.png"
            && r.relation == EdgeKind::References
    }));
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == card_rule.id
            && r.target_name == "./font.woff2"
            && r.relation == EdgeKind::References
    }));
    assert!(!ext
        .pending_refs
        .iter()
        .any(|r| r.target_name.starts_with("data:")));

    // @keyframes nested var() ref scoped under pulse
    assert!(ext.pending_refs.iter().any(|r| {
        r.from_id == kf.id && r.target_name == "--pulse-min" && r.relation == EdgeKind::References
    }));

    // @media nested rule extracts var() ref
    let media_card_rules: Vec<_> = ext
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Class && n.label == ".card")
        .collect();
    assert_eq!(media_card_rules.len(), 2);

    for edge in &ext.edges {
        assert_eq!(edge.confidence, Confidence::Extracted);
        validate_provenance(edge).unwrap();
    }

    let again = CssExtractor.extract(&input).unwrap();
    assert_eq!(ext.nodes, again.nodes);
    assert_eq!(ext.edges, again.edges);
    assert_eq!(ext.pending_refs, again.pending_refs);
}

#[test]
fn css_package_bundles_fingerprint_textproto() {
    use lattice_core::LanguagePackage;
    assert_eq!(CssLanguagePackage.language(), "css");
    assert_eq!(CssLanguagePackage.fingerprint().unwrap().language, "css");
    assert_eq!(CssLanguagePackage.extractors().len(), 1);
}
