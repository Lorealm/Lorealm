<script lang="ts">
	import { t } from '#lib/stores/i18n.svelte.js';
	import { tooltip } from '../stores/tooltip.svelte.ts';
	import type { Snippet } from 'svelte';
	import { Maximize2 } from '@lucide/svelte';
	import MaximizeOverlay from './MaximizeOverlay.svelte';
	import PluginSlotView from './PluginSlotView.svelte';
	import TokenBadge from './TokenBadge.svelte';
	import { pluginsStore } from '#lib/stores/plugins.svelte.js';

	let {
		label,
		hint,
		tokenText,
		maximizable = true,
		fill = false,
		actions,
		editor,
		editorKind
	}: {
		label?: string;
		/** Explanatory text behind a `?` next to the label. */
		hint?: string;
		/** Text the token badge measures. Omit on fields that never reach the model. */
		tokenText?: string;
		maximizable?: boolean;
		/** Stretch to the parent's height rather than sizing to the editor. */
		fill?: boolean;
		/** Extra controls for the header row, left of the token badge. */
		actions?: Snippet;
		/** The editor itself. `fill` is true when it should stretch to fill the overlay. */
		editor: Snippet<[boolean]>;
		/** Lets plugins fill the full-screen margin, as `text_editor["<editorKind>"]`. */
		editorKind?: string;
	} = $props();

	let maximized = $state(false);
	let body = $state<HTMLElement | null>(null);

	const slots = $derived(
		maximized && editorKind ? pluginsStore.slots(`text_editor["${editorKind}"]`) : []
	);

	$effect(() => {
		if (editorKind) void pluginsStore.load();
	});

	/** Types `text` at the editor's cursor, for a plugin in the margin. */
	async function insert(text: string) {
		const cm = body?.querySelector<HTMLElement>('.cm-editor');
		if (cm) {
			const { EditorView } = await import('@codemirror/view');
			const view = EditorView.findFromDOM(cm);
			if (!view || view.state.readOnly) return;
			view.dispatch({ ...view.state.replaceSelection(text), scrollIntoView: true });
			view.focus();
			return;
		}
		const area = body?.querySelector('textarea');
		if (!area || area.readOnly) return;
		area.setRangeText(text, area.selectionStart, area.selectionEnd, 'end');
		area.dispatchEvent(new Event('input', { bubbles: true }));
		area.focus();
	}
</script>

<div class="field" class:fill>
	<div class="head">
		{#if label}<span class="label">{label}</span>{/if}
		{#if hint}
			<button
				type="button"
				class="hint"
				{@attach tooltip(hint)}
				aria-label={t.components.field.help({ label: label ?? t.components.field.fallbackLabel })}
				>?</button
			>
		{/if}
		<span class="spacer"></span>
		{@render actions?.()}
		{#if tokenText !== undefined}<TokenBadge text={tokenText} />{/if}
		{#if maximizable}
			<button
				type="button"
				class="maximize"
				{@attach tooltip(t.components.field.maximize)}
				aria-label={t.components.field.maximizeField({
					label: label ?? t.components.field.fallbackLabel
				})}
				onclick={() => (maximized = true)}
			>
				<Maximize2 size={13} />
			</button>
		{/if}
	</div>

	{#if !maximized}
		{@render editor(false)}
	{:else}
		<div class="placeholder" aria-hidden="true">{t.components.field.editingFullScreen}</div>
	{/if}
</div>

{#if maximized}
	<MaximizeOverlay title={label ?? t.components.field.edit} onclose={() => (maximized = false)}>
		{#snippet actions()}
			{#if tokenText !== undefined}<TokenBadge text={tokenText} />{/if}
		{/snippet}
		<div class="overlayRow" class:margin={slots.length > 0}>
			<div class="overlayBody" bind:this={body}>
				{@render editor(true)}
			</div>
			{#if slots.length > 0}
				<aside class="plugins">
					{#each slots as slot (slot.key)}
						<PluginSlotView {slot} {insert} />
					{/each}
				</aside>
			{/if}
		</div>
	</MaximizeOverlay>
{/if}

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: var(--spacing-xs);
		min-width: 0;
	}
	.field.fill {
		flex: 1 1 auto;
		min-height: 0;
	}
	.head {
		display: flex;
		align-items: center;
		gap: var(--spacing-xs);
		min-height: 20px;
	}
	.label {
		color: var(--color-text-secondary);
		font-family: var(--font-family-body);
		font-size: var(--font-size-base);
	}
	.spacer {
		flex: 1 1 auto;
	}
	.hint {
		flex: 0 0 auto;
		width: 16px;
		height: 16px;
		padding: 0;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		border-radius: var(--radius-full);
		background-color: var(--color-bg-elevated-3);
		color: var(--color-text-secondary);
		font-size: var(--font-size-xs);
		line-height: 1;
		cursor: help;
	}
	.hint:hover {
		background-color: var(--color-hover);
		color: var(--color-text-accent);
	}
	.maximize {
		flex: 0 0 auto;
		display: inline-flex;
		align-items: center;
		padding: 2px 5px;
		background-color: transparent;
		color: var(--color-text-muted);
		border-radius: var(--radius-sm);
	}
	.maximize:hover {
		background-color: var(--color-hover);
		color: var(--color-text-accent);
	}
	.placeholder {
		display: flex;
		align-items: center;
		justify-content: center;
		border: 1px dashed var(--color-border-subtle);
		border-radius: var(--radius-md);
		padding: var(--spacing-lg);
		color: var(--color-text-muted);
		font-size: var(--font-size-sm);
	}
	.overlayRow {
		flex: 1 1 auto;
		min-height: 0;
		display: grid;
		grid-template-columns: 1fr minmax(0, var(--width-content-max)) 1fr;
		grid-template-rows: minmax(0, 1fr);
		gap: var(--spacing-lg);
	}
	.overlayRow.margin {
		grid-template-columns: 1fr minmax(0, var(--width-content-max)) minmax(200px, 1fr);
	}
	.overlayBody {
		grid-column: 2;
		min-height: 0;
		display: flex;
		flex-direction: column;
	}
	.plugins {
		grid-column: 3;
		min-height: 0;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: var(--spacing-md);
	}
</style>
