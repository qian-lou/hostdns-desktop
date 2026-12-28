import { Button } from '@/components/ui/button';

const EXAMPLES = [
  { rule: '10.0.0.10 api.dev.com', note: '只匹配这个域名' },
  { rule: '10.0.0.11 *.dev.com', note: '匹配全部子域名' },
  { rule: 'a.test.com CNAME b.prod.com', note: '跟随另一个域名' },
];

/** Starting points shown while a group has no rules. / 分组为空时的起步示例。 */
export function EditorEmptyHint({
  onInsert,
  onImport,
}: {
  onInsert: (rule: string) => void;
  onImport: () => void;
}) {
  return (
    <div className="pointer-events-none absolute inset-x-0 top-14 pl-14 pr-6">
      <h2 className="text-xl font-semibold leading-8">写下第一条规则</h2>
      <p className="mt-0.5 text-sm text-muted-foreground">
        每行一条，先写目标地址，再写域名。点击示例可以直接插入。
      </p>
      <ul className="-ml-2.5 mt-4 w-fit">
        {EXAMPLES.map((example) => (
          <li key={example.rule}>
            <Button
              variant="ghost"
              onClick={() => onInsert(example.rule)}
              className="pointer-events-auto grid h-9 w-full grid-cols-[230px_auto] justify-start gap-4 px-2.5 text-left font-normal text-foreground"
            >
              <code className="font-mono text-xs">{example.rule}</code>
              <span className="text-sm text-muted-foreground">{example.note}</span>
            </Button>
          </li>
        ))}
      </ul>
      <Button
        variant="link"
        onClick={onImport}
        className="pointer-events-auto mt-3 px-0 font-normal decoration-muted-foreground/50 hover:decoration-foreground"
      >
        从系统 hosts 文件导入
      </Button>
    </div>
  );
}
