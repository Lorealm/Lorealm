<script lang="ts">
	import type { InputSpec } from '#lib/types/blueprint.js';
	import type { SettingsItem } from '#lib/types/plugins.js';
	import InputControl from '../../realms/InputControl.svelte';
	import Self from './LayoutItem.svelte';

	let {
		item,
		specs,
		values,
		onchange
	}: {
		item: SettingsItem;
		specs: Record<string, InputSpec>;
		values: Record<string, unknown>;
		onchange: (name: string, next: unknown) => void;
	} = $props();

	let tab = $state(0);
</script>

{#snippet items(list: SettingsItem[])}
	{#each list as child, i (i)}
		<Self item={child} {specs} {values} {onchange} />
	{/each}
{/snippet}

{#if typeof item === 'string'}
	{@const spec = specs[item]}
	<div class="field">
		<span class="label">{spec.name}</span>
		{#if spec.doc}<span class="hint">{spec.doc}</span>{/if}
		<InputControl
			ty={spec}
			value={values[spec.name]}
			ariaLabel={spec.name}
			onchange={(next) => onchange(spec.name, next)}
		/>
	</div>
{:else if 'Group' in item}
	<fieldset class="group">
		<legend>{item.Group[0]}</legend>
		{@render items(item.Group[1])}
	</fieldset>
{:else if 'Row' in item}
	<div class="row">{@render items(item.Row)}</div>
{:else if 'Column' in item}
	<div class="column">{@render items(item.Column)}</div>
{:else}
	{@const tabs = item.Tabs}
	<div class="column">
		<div class="tabs" role="tablist">
			{#each tabs as { Tab: [title] }, i (i)}
				<button
					type="button"
					role="tab"
					aria-selected={tab === i}
					class:active={tab === i}
					onclick={() => (tab = i)}>{title}</button
				>
			{/each}
		</div>
		<div class="column" role="tabpanel">
			{@render items((tabs[tab] ?? tabs[0])?.Tab[1] ?? [])}
		</div>
	</div>
{/if}

<style>
	.field,
	.column,
	.group {
		display: flex;
		flex-direction: column;
		gap: var(--spacing-lg);
		min-width: 0;
	}
	.field {
		gap: var(--spacing-sm);
	}
	.label {
		font-family: var(--font-family-mono);
		font-size: var(--font-size-sm);
	}
	.hint {
		color: var(--color-text-secondary);
		font-size: var(--font-size-sm);
		white-space: pre-line;
	}

	.group {
		margin: 0;
		padding: var(--spacing-md) var(--spacing-lg) var(--spacing-lg);
		border: 1px solid var(--color-border-subtle);
		border-radius: var(--radius-md);
	}
	legend {
		padding: 0 var(--spacing-xs);
		font-family: var(--font-family-heading);
	}

	.row {
		display: flex;
		flex-wrap: wrap;
		gap: var(--spacing-lg);
	}
	.row > :global(*) {
		flex: 1 1 160px;
	}

	.tabs {
		display: flex;
		gap: var(--spacing-xs);
		border-bottom: 1px solid var(--color-border-subtle);
	}
	.tabs button {
		padding: var(--spacing-sm) var(--spacing-md);
		background: transparent;
		border: none;
		border-bottom: 2px solid transparent;
		color: var(--color-text-muted);
	}
	.tabs button:hover {
		color: var(--color-text-secondary);
	}
	.tabs button.active {
		border-bottom-color: var(--color-primary-light);
		color: var(--color-text-primary);
	}
</style>
