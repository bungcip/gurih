import re

file_path = 'crates/gurih_runtime/tests/workflow_extension_test.rs'
with open(file_path, 'r') as f:
    content = f.read()

replacement = r"""
    schema.workflows.insert(workflow.name, workflow.clone());
    schema.workflow_by_entity.insert(workflow.entity, workflow.name);
"""

content = re.sub(r'schema\.workflows\.insert\(workflow\.name, workflow\);', replacement, content)

with open(file_path, 'w') as f:
    f.write(content)
