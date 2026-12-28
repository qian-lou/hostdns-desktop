import { useEffect, useRef } from 'react';
import { basicSetup } from 'codemirror';
import {
  EditorState,
  RangeSetBuilder,
  StateEffect,
  StateField,
  type Extension,
} from '@codemirror/state';
import {
  Decoration,
  EditorView,
  ViewPlugin,
  WidgetType,
  type DecorationSet,
  type ViewUpdate,
} from '@codemirror/view';
import type { GroupDiagnostics } from '@/lib/types';

const IPV4_RE = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;

function isIpToken(token: string): boolean {
  if (IPV4_RE.test(token)) return true;
  if (!token.includes(':') || !/^[0-9a-fA-F:.]+$/.test(token)) return false;
  try {
    new URL(`http://[${token}]/`);
    return true;
  } catch {
    return false;
  }
}

/** Highlight comments, IP tokens and wildcard patterns on visible lines. */
const hostsSyntaxPlugin = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = buildSyntaxDecorations(view);
    }
    update(update: ViewUpdate) {
      if (update.docChanged || update.viewportChanged) {
        this.decorations = buildSyntaxDecorations(update.view);
      }
    }
  },
  { decorations: (plugin) => plugin.decorations },
);

function buildSyntaxDecorations(view: EditorView): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  for (const { from, to } of view.visibleRanges) {
    let pos = from;
    while (pos <= to) {
      const line = view.state.doc.lineAt(pos);
      const text = line.text;
      if (/^\s*#!\s*(environment|general|internal|forward)\b/.test(text)) {
        builder.add(line.from, line.to, Decoration.mark({ class: 'cm-hosts-directive' }));
        pos = line.to + 1;
        continue;
      }
      const commentIdx = text.indexOf('#');
      const code = commentIdx >= 0 ? text.slice(0, commentIdx) : text;
      const tokens = code.trim().split(/\s+/).filter(Boolean);
      const isCnameLine = tokens.length >= 2 && tokens[1].toLowerCase() === 'cname';
      const tokenRe = /\S+/g;
      let match: RegExpExecArray | null;
      let tokenIndex = 0;
      while ((match = tokenRe.exec(code)) !== null) {
        const start = line.from + match.index;
        const end = start + match[0].length;
        if (isCnameLine) {
          builder.add(start, end, Decoration.mark({ class: 'cm-hosts-cname' }));
        } else if (tokenIndex === 0) {
          builder.add(
            start,
            end,
            Decoration.mark({
              class: isIpToken(match[0]) ? 'cm-hosts-ip' : 'cm-hosts-ip-invalid',
            }),
          );
        } else if (match[0].startsWith('*.')) {
          builder.add(start, end, Decoration.mark({ class: 'cm-hosts-wildcard' }));
        }
        tokenIndex += 1;
      }
      if (commentIdx >= 0) {
        builder.add(
          line.from + commentIdx,
          line.to,
          Decoration.mark({ class: 'cm-hosts-comment' }),
        );
      }
      pos = line.to + 1;
    }
  }
  return builder.finish();
}

class InlineWarningWidget extends WidgetType {
  constructor(
    readonly text: string,
    readonly kind: 'error' | 'conflict',
  ) {
    super();
  }
  eq(other: InlineWarningWidget) {
    return other.text === this.text && other.kind === this.kind;
  }
  toDOM() {
    const span = document.createElement('span');
    span.className = `cm-hosts-inline-warning ${
      this.kind === 'error' ? 'cm-hosts-inline-error' : 'cm-hosts-inline-conflict'
    }`;
    span.textContent = `⚠ ${this.text}`;
    return span;
  }
  ignoreEvent() {
    return true;
  }
}

const setDiagnosticsEffect = StateEffect.define<GroupDiagnostics>();

interface DiagnosticsState {
  decorations: DecorationSet;
  diagnostics: GroupDiagnostics | null;
}

function buildDiagnosticDecorations(
  state: EditorState,
  diagnostics: GroupDiagnostics,
): DecorationSet {
  const ranges: Array<{ from: number; to: number; deco: Decoration }> = [];
  const errorLines = new Set<number>();
  const lineCount = state.doc.lines;
  for (const error of diagnostics.errors) {
    if (error.line < 1 || error.line > lineCount) continue;
    errorLines.add(error.line);
    const line = state.doc.line(error.line);
    ranges.push({
      from: line.from,
      to: line.from,
      deco: Decoration.line({ class: 'cm-hosts-error-line' }),
    });
    ranges.push({
      from: line.to,
      to: line.to,
      deco: Decoration.widget({
        widget: new InlineWarningWidget(error.message, 'error'),
        side: 1,
      }),
    });
  }
  for (const conflict of diagnostics.conflicts) {
    if (conflict.line < 1 || conflict.line > lineCount) continue;
    if (errorLines.has(conflict.line)) continue;
    const line = state.doc.line(conflict.line);
    ranges.push({
      from: line.from,
      to: line.from,
      deco: Decoration.line({ class: 'cm-hosts-conflict-line' }),
    });
    ranges.push({
      from: line.to,
      to: line.to,
      deco: Decoration.widget({
        widget: new InlineWarningWidget(
          `被「${conflict.overriddenBy}」覆盖（${conflict.pattern}）`,
          'conflict',
        ),
        side: 1,
      }),
    });
  }
  for (const exception of diagnostics.exceptions) {
    if (exception.line < 1 || exception.line > lineCount || errorLines.has(exception.line)) continue;
    const line = state.doc.line(exception.line);
    const more = exception.total - exception.domains.length;
    const domains = `${exception.domains.join('、')}${more > 0 ? ` 等 ${exception.total} 个` : ''}`;
    ranges.push({
      from: line.to,
      to: line.to,
      deco: Decoration.widget({
        widget: new InlineWarningWidget(
          `不含 ${domains}：「${exception.groupName}」中有精确规则`,
          'conflict',
        ),
        side: 1,
      }),
    });
  }
  ranges.sort((a, b) => a.from - b.from || Number(a.to === a.from) - Number(b.to === b.from));
  const builder = new RangeSetBuilder<Decoration>();
  for (const range of ranges) {
    builder.add(range.from, range.to, range.deco);
  }
  return builder.finish();
}

const diagnosticsField = StateField.define<DiagnosticsState>({
  create: () => ({ decorations: Decoration.none, diagnostics: null }),
  update(value, tr) {
    let diagnostics = value.diagnostics;
    let changed = false;
    for (const effect of tr.effects) {
      if (effect.is(setDiagnosticsEffect)) {
        diagnostics = effect.value;
        changed = true;
      }
    }
    if (changed || tr.docChanged) {
      return {
        decorations: diagnostics
          ? buildDiagnosticDecorations(tr.state, diagnostics)
          : Decoration.none,
        diagnostics,
      };
    }
    return value;
  },
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
});

const editorTheme: Extension = EditorView.theme({
  '&': {
    backgroundColor: 'transparent',
    color: 'var(--foreground)',
    fontSize: '12.5px',
    height: '100%',
  },
  '.cm-scroller': {
    fontFamily: 'var(--mono)',
    lineHeight: '1.7',
    overflow: 'auto',
  },
  '.cm-content': {
    padding: '12px 0',
    caretColor: 'var(--foreground)',
  },
  '.cm-gutters': {
    backgroundColor: 'transparent',
    color: 'var(--muted-foreground)',
    border: 'none',
    paddingLeft: '12px',
  },
  '.cm-lineNumbers .cm-gutterElement': {
    padding: '0 12px 0 0',
    minWidth: '28px',
  },
  '.cm-activeLine': {
    backgroundColor: 'color-mix(in oklab, var(--foreground) 4%, transparent)',
  },
  '.cm-activeLineGutter': {
    backgroundColor: 'transparent',
    color: 'var(--foreground)',
  },
  '.cm-cursor, .cm-dropCursor': {
    borderLeftColor: 'var(--foreground)',
  },
  '&.cm-focused': {
    outline: 'none',
  },
  '.cm-selectionBackground, &.cm-focused .cm-selectionBackground': {
    backgroundColor: 'color-mix(in oklab, var(--brand) 24%, transparent)',
  },
  '.cm-foldGutter': {
    display: 'none',
  },
  '.cm-tooltip': {
    backgroundColor: 'var(--popover)',
    color: 'var(--popover-foreground)',
    border: '1px solid var(--border)',
  },
});

const emptyDiagnostics: GroupDiagnostics = {
  groupId: '',
  errors: [],
  conflicts: [],
  exceptions: [],
};

export interface RuleEditorProps {
  groupId: string;
  content: string;
  diagnostics: GroupDiagnostics | undefined;
  onChange: (content: string) => void;
  readOnly?: boolean;
  /** Line to scroll to, such as the start of a team environment. */
  revealLine?: number;
}

export function RuleEditor({
  groupId,
  content,
  diagnostics,
  onChange,
  readOnly = false,
  revealLine,
}: RuleEditorProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  useEffect(() => {
    if (!containerRef.current) return;
    const view = new EditorView({
      parent: containerRef.current,
      state: EditorState.create({
        doc: content,
        extensions: [
          basicSetup,
          editorTheme,
          hostsSyntaxPlugin,
          diagnosticsField,
          EditorView.lineWrapping,
          readOnly ? [EditorState.readOnly.of(true), EditorView.editable.of(false)] : [],
          EditorView.updateListener.of((update) => {
            if (update.docChanged && !readOnly) {
              onChangeRef.current(update.state.doc.toString());
            }
          }),
        ],
      }),
    });
    viewRef.current = view;
    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // Editor instance is recreated per item/readOnly mode; content sync is handled below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [groupId, readOnly]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (content !== current) {
      view.dispatch({ changes: { from: 0, to: current.length, insert: content } });
    }
  }, [content]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({ effects: setDiagnosticsEffect.of(diagnostics ?? emptyDiagnostics) });
  }, [diagnostics]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view || !revealLine || revealLine > view.state.doc.lines) return;
    view.dispatch({
      effects: EditorView.scrollIntoView(view.state.doc.line(revealLine).from, {
        y: 'start',
        yMargin: 12,
      }),
    });
  }, [groupId, revealLine]);

  return <div ref={containerRef} className="h-full min-h-0 w-full overflow-hidden" />;
}
