import re

logic_test_file = 'crates/gurih_plugins/tests/finance_logic_test.rs'
with open(logic_test_file, 'r') as f:
    content = f.read()

content = content.replace(
    'workflows,',
    'workflows,\n        workflow_by_entity,'
)

with open(logic_test_file, 'w') as f:
    f.write(content)
