export type Construct = 'var' | 'proc' | 'cmd' | 'tag' | 'doc' | null;

type Frame = Exclude<Construct, null> | 'array' | 'object';

const OPENERS: { k: Frame; open: string; close: string }[] = [
	{ k: 'var', open: '{{', close: '}}' },
	{ k: 'tag', open: '{#', close: '#}' },
	{ k: 'doc', open: '[[', close: ']]' },
	{ k: 'proc', open: '@[', close: ']' },
	{ k: 'cmd', open: '$[', close: ']' },
	{ k: 'array', open: '[', close: ']' },
	{ k: 'object', open: '{', close: '}' }
];

/**
 * Constructs whose bodies are expressions
 */
const EXPR_BODY = new Set<Frame>(['var', 'tag', 'proc', 'cmd', 'array', 'object']);

/** Frames that are containers rather than constructs a caller completes in. */
const ANONYMOUS = new Set<Frame>(['array', 'object']);

export function activeConstruct(before: string): Construct {
	const stack: Frame[] = [];

	let i = 0;
	scan: while (i < before.length) {
		const top = stack[stack.length - 1];

		if (top) {
			const close = OPENERS.find((o) => o.k === top)!.close;
			if (before.startsWith(close, i)) {
				stack.pop();
				i += close.length;
				continue;
			}
			if (before[i] === '"') {
				// Unterminated: everything left is inside the string.
				const end = findStringEnd(before, i);
				if (end === -1) return report(stack);
				i = end;
				continue;
			}
		}

		const inExpr = !!top && EXPR_BODY.has(top);
		for (const o of OPENERS) {
			if (ANONYMOUS.has(o.k) && !inExpr) continue;
			if (before.startsWith(o.open, i)) {
				stack.push(o.k);
				i += o.open.length;
				continue scan;
			}
		}
		i++;
	}

	return report(stack);
}

/** Index just past the string literal starting at `start`, or -1 if unclosed. */
function findStringEnd(text: string, start: number): number {
	for (let i = start + 1; i < text.length; i++) {
		if (text[i] === '\\') i++;
		else if (text[i] === '"') return i + 1;
	}
	return -1;
}

/** The innermost frame that names a construct callers care about. */
function report(stack: Frame[]): Construct {
	for (let i = stack.length - 1; i >= 0; i--) {
		if (!ANONYMOUS.has(stack[i])) return stack[i] as Construct;
	}
	return null;
}

export interface CallSite {
	kind: 'proc' | 'cmd';
	name: string;
	/** Argument names already given. */
	named: string[];
	/** Positional arguments before the current one. */
	positional: number;
	/** The identifier typed so far. */
	typed: string;
}

type CallFrame =
	| { t: 'construct' }
	| {
			t: 'call';
			kind: 'proc' | 'cmd';
			name: string;
			named: string[];
			positional: number;
			from: number;
	  }
	| { t: 'group'; close: string };

const CALL_HEAD = /^([@$])\[-?\s*([A-Za-z_][\w.]*)\s*(\()?/;
const NAMED_ARG = /^\s*([A-Za-z_]\w*)\s*:/;
const ARG_START = /^\s*([A-Za-z_]\w*)?$/;
const GROUP_CLOSE: Record<string, string> = { '(': ')', '[': ']', '{': '}' };

export function callAt(text: string): CallSite | null {
	const stack: CallFrame[] = [];

	for (let i = 0; i < text.length; i++) {
		const top = stack[stack.length - 1];
		const head = text[i] === '@' || text[i] === '$' ? CALL_HEAD.exec(text.slice(i, i + 200)) : null;

		if (head) {
			if (head[3]) {
				stack.push({ t: 'construct' });
				stack.push({
					t: 'call',
					kind: head[1] === '@' ? 'proc' : 'cmd',
					name: head[2],
					named: [],
					positional: 0,
					from: i + head[0].length
				});
			} else {
				stack.push({ t: 'construct' });
			}
			i += head[0].length - 1;
			continue;
		}

		if (!top) continue;

		const c = text[i];
		if (c === '"') {
			const end = findStringEnd(text, i);
			if (end === -1) return null;
			i = end - 1;
		} else if (c in GROUP_CLOSE) {
			stack.push({ t: 'group', close: GROUP_CLOSE[c] });
		} else if (top.t === 'group' && c === top.close) {
			stack.pop();
		} else if (top.t === 'call' && c === ',') {
			countArg(top, text.slice(top.from, i));
			top.from = i + 1;
		} else if (top.t === 'call' && c === ')') {
			stack.pop();
		} else if (top.t === 'construct' && c === ']') {
			stack.pop();
		}
	}

	const top = stack[stack.length - 1];
	if (top?.t !== 'call') return null;
	const typing = ARG_START.exec(text.slice(top.from));
	if (!typing) return null;

	return {
		kind: top.kind,
		name: top.name,
		named: top.named,
		positional: top.positional,
		typed: typing[1] ?? ''
	};
}

function countArg(call: Extract<CallFrame, { t: 'call' }>, arg: string): void {
	const named = NAMED_ARG.exec(arg);
	if (named) call.named.push(named[1]);
	else if (arg.trim() !== '') call.positional++;
}
