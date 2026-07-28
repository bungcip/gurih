import os
import re

files_to_update = [
    'crates/gurih_runtime/src/data.rs',
    'crates/gurih_runtime/src/workflow.rs',
]

pattern1 = re.compile(r'self\.schema\s*\.workflows\s*\.values\(\)\s*\.find\(\|w\| w\.entity == Symbol::from\(entity_name\)\)')
repl1 = r'self.schema.get_workflow_for_entity(entity_name)'

pattern2 = re.compile(r'self\.schema\.workflows\.values\(\)\.find\(\|w\| w\.entity == rel\.target_entity\)')
repl2 = r'self.schema.get_workflow_for_entity(rel.target_entity.as_str())'

pattern3 = re.compile(r'schema\s*\.workflows\s*\.values\(\)\s*\.find\(\|w\| w\.entity == Symbol::from\(entity_name\)\)')
repl3 = r'schema.get_workflow_for_entity(entity_name)'

for filepath in files_to_update:
    with open(filepath, 'r') as f:
        content = f.read()

    content = pattern1.sub(repl1, content)
    content = pattern2.sub(repl2, content)
    content = pattern3.sub(repl3, content)

    with open(filepath, 'w') as f:
        f.write(content)
