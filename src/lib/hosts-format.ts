import type { RuleGroup } from './types';

export interface ImportedGroup {
  name: string;
  content: string;
}

const SEPARATOR_RE = /^={3,}\s*$/;
const TITLE_RE = /^#\s*(?:Title|标题)\s*[:：]\s*(.*)$/i;

/**
 * Parse SwitchHosts-compatible multi-scheme text into groups.
 * Supports `======` separators and `# Title:` / `# 标题:` headers.
 */
export function parseSwitchHosts(text: string): ImportedGroup[] {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const blocks: string[][] = [];
  let current: string[] = [];
  for (const line of lines) {
    if (SEPARATOR_RE.test(line)) {
      blocks.push(current);
      current = [];
    } else {
      current.push(line);
    }
  }
  blocks.push(current);

  const groups: ImportedGroup[] = [];
  for (const block of blocks) {
    if (block.every((line) => line.trim() === '')) continue;
    let name = '';
    const contentLines: string[] = [];
    for (const line of block) {
      const titleMatch = line.match(TITLE_RE);
      if (titleMatch && !name) {
        name = titleMatch[1].trim() || '未命名分组';
        continue;
      }
      contentLines.push(line);
    }
    const content = contentLines.join('\n').replace(/^\n+|\n+$/g, '');
    groups.push({
      name: name || (groups.length === 0 && blocks.length === 1 ? '导入的 Hosts' : `导入分组 ${groups.length + 1}`),
      content,
    });
  }
  return groups;
}

/** Export groups in SwitchHosts-compatible text format. */
export function exportSwitchHosts(groups: RuleGroup[]): string {
  return groups
    .map((group) => {
      const header = [`# Title: ${group.name}`, `# Kind: ${group.kind}`].join('\n');
      const body = group.content.trim();
      return body ? `${header}\n${body}` : header;
    })
    .join('\n\n======\n\n');
}
