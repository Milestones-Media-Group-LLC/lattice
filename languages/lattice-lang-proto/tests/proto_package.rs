//! Integration tests for the self-contained `lattice-lang-proto` language package crate.

use lattice_core::{
    AdapterCapability, EdgeKind, FileExtractor, FileInput, LanguagePackage, NodeKind,
};
use lattice_lang_proto::{ProtoExtractor, ProtoLanguagePackage};

const PROTO_SAMPLE: &str = r#"syntax = "proto3";
package mmg.demo.v1;

import "google/protobuf/any.proto";

enum Status {
  STATUS_UNSPECIFIED = 0;
  STATUS_OK = 1;
}

message Order {
  string id = 1;
  google.protobuf.Any payload = 2;
}

service LedgerService {
  rpc SubmitOrder(Order) returns (Order);
}
"#;

#[test]
fn proto_package_extracts_messages_enums_services_rpcs_imports_and_any_markers() {
    assert_eq!(ProtoLanguagePackage.language(), "protobuf");
    assert_eq!(ProtoLanguagePackage.extractors().len(), 1);

    let input = FileInput {
        rel_path: "proto/mmg/demo/v1/ledger.proto",
        content_hash: "pr1",
        bytes: PROTO_SAMPLE.as_bytes(),
    };
    let analysis = ProtoExtractor
        .analyze(
            &input,
            &[AdapterCapability::Graph, AdapterCapability::Complexity],
        )
        .expect("analyze proto");
    let ext = &analysis.extraction;

    for (label, kind) in [
        ("Status", NodeKind::Enum),
        ("Order", NodeKind::Message),
        ("LedgerService", NodeKind::Service),
        ("SubmitOrder", NodeKind::Rpc),
    ] {
        assert!(
            ext.nodes.iter().any(|n| n.label == label && n.kind == kind),
            "missing Proto symbol {label} ({kind:?})"
        );
    }
    assert!(ext
        .pending_refs
        .iter()
        .any(|r| r.relation == EdgeKind::Imports && r.target_name == "google/protobuf/any.proto"));
    assert!(analysis
        .unknown_edges
        .iter()
        .any(|u| u.kind == "dynamic_any"));
}
