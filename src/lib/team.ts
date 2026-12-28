import type { AppConfig, RuleLineError, TeamEnvironment } from './types';

/** Section layout of a team document; the core remains the source of truth. */
export interface TeamSections {
  environments: string[];
  /** Name of the environment owning a line, or null for shared rules. */
  environmentAt: (line: number) => string | null;
  errors: RuleLineError[];
}

/** `#! environment 名称` and `#! general` split a hosts file into sections. */
export function parseTeamSections(content: string): TeamSections {
  const environments: string[] = [];
  const errors: RuleLineError[] = [];
  const starts: Array<{ line: number; name: string | null }> = [];
  content.split('\n').forEach((raw, index) => {
    const match = raw.trim().match(/^#!(\s*)(\S+)\s*(.*)$/);
    if (!match) return;
    const [, space, keyword, rest] = match;
    const line = index + 1;
    const name = rest.split(/\s+/).filter(Boolean).join(' ');
    if (keyword === 'environment') {
      if (!name) {
        errors.push({ line, message: '环境缺少名称，格式应为: #! environment 名称', raw });
        return;
      }
      if (!environments.includes(name)) environments.push(name);
      starts.push({ line, name });
    } else if (keyword === 'general') {
      starts.push({ line, name: null });
    } else if (keyword !== 'internal' && keyword !== 'forward' && space) {
      errors.push({ line, message: `未知的团队配置指令: ${keyword}`, raw });
    }
  });
  return {
    environments,
    errors,
    environmentAt: (line) => starts.filter((start) => start.line <= line).at(-1)?.name ?? null,
  };
}

/** Line where an environment starts, for scrolling the editor to it. */
export function environmentLine(content: string, name: string): number | undefined {
  const sections = parseTeamSections(content);
  const count = content.split('\n').length;
  for (let line = 1; line <= count; line += 1) {
    if (sections.environmentAt(line) === name) return line;
  }
  return undefined;
}

export interface EnvironmentOption {
  id: string;
  name: string;
  enabled: boolean;
  /** Subscription that delivers it, or null for the user's own. */
  team: string | null;
}

/** The user's environments followed by those delivered by the team. */
export function listEnvironments(config: AppConfig, team: TeamEnvironment[]): EnvironmentOption[] {
  return [
    ...config.groups
      .filter((group) => group.kind === 'environment')
      .map((group) => ({ id: group.id, name: group.name, enabled: group.enabled, team: null })),
    ...team.map((environment) => ({
      id: environment.id,
      name: environment.name,
      enabled: true,
      team: environment.subscriptionName,
    })),
  ];
}

/**
 * Turn this computer's setup into a team document: active general rules are shared,
 * every environment becomes a section.
 */
export function exportTeamDocument(config: AppConfig): string {
  const blocks = [
    '# HostDNS 团队配置\n# 上传到 HTTPS 地址，同事在「设置 > 远程订阅」中添加该地址即可使用',
  ];
  const directives = [
    ...config.internalDomains.map((domain) => `#! internal ${domain}`),
    ...config.conditionalForwarders.map(
      (item) => `#! forward ${item.suffix} ${item.upstreams.join(' ')}`,
    ),
  ];
  if (directives.length > 0) blocks.push(directives.join('\n'));
  for (const id of config.activeGeneralGroups) {
    const group = config.groups.find((item) => item.id === id && item.enabled);
    if (group?.content.trim()) blocks.push(`# ${group.name}\n${group.content.trim()}`);
  }
  for (const group of config.groups) {
    if (group.kind !== 'environment') continue;
    blocks.push(`#! environment ${group.name}\n${group.content.trim()}`.trim());
  }
  return `${blocks.join('\n\n')}\n`;
}
