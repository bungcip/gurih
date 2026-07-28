# Search and replace in crates/gurih_runtime/src/data.rs
sed -i 's/self\.schema\.workflows\.values()\n *\.find(|w| w\.entity == Symbol::from(entity_name))/self.schema.get_workflow_for_entity(entity_name)/g' crates/gurih_runtime/src/data.rs
