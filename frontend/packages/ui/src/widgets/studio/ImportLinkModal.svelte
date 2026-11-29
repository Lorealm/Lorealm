<script lang="ts">
	import { t } from '#lib/stores/i18n.svelte.js';
	import { fileFromUrl, importFiles } from '#lib/stores/transfer.js';
	import Modal from './sections/templates/modals/Modal.svelte';

	let { onclose }: { onclose: () => void } = $props();

	let url = $state('');
	let busy = $state(false);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		const file = await fileFromUrl(url.trim());
		busy = false;
		if (!file) return;
		onclose();
		await importFiles([file]);
	}
</script>

<Modal title={t.transfer.linkTitle} {onclose}>
	<form id="import-link" class="field" onsubmit={submit}>
		<label for="import-link-url">{t.transfer.linkLabel}</label>
		<!-- svelte-ignore a11y_autofocus -->
		<input id="import-link-url" type="url" bind:value={url} placeholder="https://" autofocus />
	</form>
	<p class="hint">{t.transfer.linkHint}</p>

	{#snippet footer()}
		<button class="primary" type="submit" form="import-link" disabled={busy || !url.trim()}>
			{t.transfer.import}
		</button>
	{/snippet}
</Modal>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: var(--spacing-xs);
	}
	.hint {
		margin: var(--spacing-sm) 0 0;
		color: var(--color-text-muted);
		font-size: var(--font-size-sm);
	}
	.primary {
		background-color: var(--color-primary-dark);
		color: var(--color-text-white);
	}
	.primary:hover:not(:disabled) {
		background-color: var(--color-primary);
	}
</style>
