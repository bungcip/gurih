pub fn get_workflow_schema(&self, entity: Symbol) -> Option<&WorkflowSchema> {
    self.workflows.values().find(|w| w.entity == entity)
}
