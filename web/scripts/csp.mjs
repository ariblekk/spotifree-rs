import { createHash } from 'node:crypto';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse } from 'parse5';

// Hash only trusted build output, never markup from an HTTP response.
export async function writeCspHashes({ dir }) {
  const root = fileURLToPath(dir);
  const hashes = { script: new Set(), style: new Set() };
  function visit(node) {
    const kind = node.tagName;
    if (kind === 'style' || (kind === 'script' && !node.attrs.some(a => a.name === 'src'))) {
      const text = node.childNodes.map(n => n.value).join('');
      hashes[kind].add(createHash('sha256').update(text).digest('base64'));
    }
    node.childNodes?.forEach(visit);
  }
  for (const file of await readdir(root, { recursive: true })) {
    if (file.endsWith('.html')) visit(parse(await readFile(join(root, file), 'utf8')));
  }
  await writeFile(join(root, 'csp-hashes.json'), JSON.stringify({
    script: [...hashes.script].sort(), style: [...hashes.style].sort(),
  }));
}
