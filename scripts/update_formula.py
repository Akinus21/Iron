#!/usr/bin/env python3
"""Update iron.rb homebrew formula with new version/sha/bottle info."""
import re, sys, os

formula_path = sys.argv[1]
ver = os.environ['VER']
source_sha = os.environ['SOURCE_SHA']
root_url = os.environ['ROOT_URL']
x86_sha = os.environ['X86_64_SHA']
arm_sha = os.environ['ARM64_SHA']

with open(formula_path) as f:
    c = f.read()

# Replace version
c = re.sub(r'^  version "[^"]*"', f'  version "{ver}"', c, flags=re.MULTILINE)

# Replace url
url_new = f'{root_url}/iron-v{ver}.x86_64_linux.tar.gz'
c = re.sub(r'^  url "[^"]*"', f'  url "{url_new}"', c, flags=re.MULTILINE)

# Replace source sha256
c = re.sub(r'^  sha256 "[^"]*"', f'  sha256 "{source_sha}"', c, flags=re.MULTILINE)

# Replace root_url (iron has 4 leading spaces inside bottle block)
c = re.sub(r'^    root_url "[^"]*"', f'    root_url "{root_url}"', c, flags=re.MULTILINE)

# Replace x86_64_linux hash (1 space after colon)
c = re.sub(r'x86_64_linux: "[^"]*"', f'x86_64_linux: "{x86_sha}"', c)

# Replace arm64_linux hash (2 spaces after colon)
c = re.sub(r'arm64_linux:  "[^"]*"', f'arm64_linux:  "{arm_sha}"', c)

with open(formula_path, 'w') as f:
    f.write(c)

print(f'Updated {formula_path} to version {ver}')
for line in c.split('\n'):
    if any(k in line for k in ['version', 'url', 'sha256', 'root_url', 'x86_64_linux', 'arm64_linux']):
        print(f'  {line}')
