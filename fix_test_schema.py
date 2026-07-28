import re

file_path = 'crates/gurih_runtime/tests/composition_immutability_test.rs'
with open(file_path, 'r') as f:
    content = f.read()

# Make sure workflow is added to workflow_by_entity in tests that create schemas manually
replacement = r"""
    schema.workflows.insert(Symbol::from("ParentWorkflow"), workflow);
    schema.workflow_by_entity.insert(Symbol::from("Parent"), Symbol::from("ParentWorkflow"));
"""

content = re.sub(r'schema\.workflows\.insert\(Symbol::from\("ParentWorkflow"\), workflow\);', replacement, content)

with open(file_path, 'w') as f:
    f.write(content)
