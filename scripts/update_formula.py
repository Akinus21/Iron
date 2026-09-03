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

c = re.sub(r'^  version "[^"]*"', f'  version "{ver}"', c, flags=re.MULTILINE)
url_new = f'{root_url}/iron-v{ver}.x86_64_linux.tar.gz'
c = re.sub(r'^  url "[^"]*"', f'  url "{url_new}"', c, flags=re.MULTILINE)
c = re.sub(r'^  sha256 "[^"]*"', f'  sha256 "{source_sha}"', c, flags=re.MULTILINE)
c = re.sub(r'^    root_url "[^"]*"', f'    root_url "{root_url}"', c, flags=re.MULTILINE)
pattern_x86 = r'(sha256 cellar: :any_skip_relocation, x86_64_linux: ")[^"]*(")'
replacement_x86 = r'\g<1>' + x86_sha + r'\g<2>'
c = re.sub(pattern_x86, replacement_x86, c)
pattern_arm = r'(sha256 cellar: :any_skip_relocation, arm64_linux:  ")[^"]*(")'
replacement_arm = r'\g<1>' + arm_sha + r'\g<2>'
c = re.sub(pattern_arm, replacement_arm, c)

with open(formula_path, 'w') as f:
    f.write(c)

print(f'Updated {formula_path} to version {ver}')
for line in c.split('\n'):
    if any(k in line for k in ['version', 'url', 'sha256', 'root_url', 'x86_64_linux', 'arm64_linux']):
        print(f'  {line}')
