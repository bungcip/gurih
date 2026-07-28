import re
import os

directory = 'crates/gurih_plugins/tests/'
for filename in os.listdir(directory):
    if filename.endswith(".rs"):
        file_path = os.path.join(directory, filename)
        with open(file_path, 'r') as f:
            content = f.read()

        if 'schema.workflows.insert' in content:
            # Not easy with simple replace if variable name varies, but let's check
            pass

print("Done")
