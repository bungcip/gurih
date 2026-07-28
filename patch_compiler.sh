sed -i 's/workflows: ir_workflows,/workflows: ir_workflows.clone(),\n        workflow_by_entity: ir_workflows.iter().map(|(k, v)| (v.entity, *k)).collect(),/g' crates/gurih_dsl/src/compiler.rs
