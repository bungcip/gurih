import re
import os

directory = 'crates/gurih_plugins/tests/'
for filename in os.listdir(directory):
    if filename.endswith(".rs"):
        file_path = os.path.join(directory, filename)
        with open(file_path, 'r') as f:
            content = f.read()

        # Fix schema.workflows.insert(workflow.name, workflow);
        content = re.sub(
            r'schema\.workflows\.insert\(([^,]+),\s*([^)]+)\);',
            r'schema.workflows.insert(\1, \2.clone());\n    schema.workflow_by_entity.insert(\2.entity, \1);',
            content
        )

        # Fix workflows.insert(Symbol::from("Journal"), wf); (in finance_logic_test)
        content = re.sub(
            r'workflows\.insert\(Symbol::from\("Journal"\), wf\);',
            r'workflows.insert(Symbol::from("Journal"), wf.clone());\n    workflow_by_entity.insert(wf.entity, Symbol::from("Journal"));',
            content
        )

        with open(file_path, 'w') as f:
            f.write(content)

# Special case for finance_logic_test.rs where workflow_by_entity needs to be declared
logic_test_file = 'crates/gurih_plugins/tests/finance_logic_test.rs'
with open(logic_test_file, 'r') as f:
    content = f.read()

if 'let mut workflow_by_entity' not in content and 'let mut workflows =' in content:
    content = content.replace('let mut workflows = HashMap::new();', 'let mut workflows = HashMap::new();\n    let mut workflow_by_entity = HashMap::new();')
    content = content.replace('workflows: workflows,', 'workflows,\n        workflow_by_entity,')

with open(logic_test_file, 'w') as f:
    f.write(content)
