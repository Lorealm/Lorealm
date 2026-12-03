<script lang="ts">
	import { t } from '#lib/stores/i18n.svelte.js';
	import { configStore, type SaveState } from '#lib/stores/serverConfig.svelte.js';
	import type { BackendConfig } from '#lib/types/config.js';
	import SettingsSection from '../SettingsSection.svelte';
	import Field from '../Field.svelte';
	import NumberField from '#lib/components/NumberInput.svelte';
	import { useApi } from '#lib/api/client.js';
	import { showToast } from '#lib/stores/errorToast.svelte.js';
	import { showApiError } from '#lib/stores/errorActions.js';

	const api = useApi();
	let backingUp = $state(false);

	async function backup() {
		backingUp = true;
		try {
			const { name } = await api.backups.create();
			showToast({ message: t.settings.server.backupDone({ name }), variant: 'success' });
		} catch (e) {
			showApiError(e);
		} finally {
			backingUp = false;
		}
	}

	let draft = $state($state.snapshot(configStore.config!.storage));
	let saveState = $state<SaveState>({ status: 'idle' });

	const dirty = $derived(JSON.stringify(draft) !== JSON.stringify(configStore.config!.storage));

	function setBackendType(i: number, type: BackendConfig['type']) {
		draft.backends[i] =
			type === 'postgres'
				? { type: 'postgres', connection_string: '', max_connections: 10 }
				: { type: 'memory', max_size: 1000 };
	}
	function addBackend() {
		draft.backends.push({ type: 'postgres', connection_string: '', max_connections: 10 });
	}
	function removeBackend(i: number) {
		draft.backends.splice(i, 1);
	}

	function toggleCache(on: boolean) {
		draft.cache = on
			? { redis_url: 'redis://localhost:6379', ttl_seconds: 300, key_prefix: 'lorealm' }
			: null;
	}

	function reset() {
		draft = $state.snapshot(configStore.config!.storage);
		saveState = { status: 'idle' };
	}

	async function save() {
		saveState = { status: 'saving' };
		try {
			// Normalize empty postgres connection strings to null
			const payload = $state.snapshot(draft);
			for (const b of payload.backends) {
				if (b.type === 'postgres' && !b.connection_string) b.connection_string = null;
			}
			await configStore.patch('storage', payload);
			draft = $state.snapshot(configStore.config!.storage);
			saveState = { status: 'saved' };
		} catch (e) {
			saveState = { status: 'error', message: e instanceof Error ? e.message : String(e) };
		}
	}
</script>

<SettingsSection title={t.nav.server.storage} {dirty} {saveState} onsave={save} onreset={reset}>
	<h3>{t.settings.server.backends}</h3>
	{#each draft.backends as backend, i (i)}
		<div class="backend">
			<div class="backend-head">
				<select
					value={backend.type}
					onchange={(e) => setBackendType(i, e.currentTarget.value as BackendConfig['type'])}
				>
					<option value="postgres">Postgres</option>
					<option value="memory">{t.settings.server.memory}</option>
				</select>
				<button type="button" class="remove" onclick={() => removeBackend(i)}
					>{t.settings.server.remove}</button
				>
			</div>

			{#if backend.type === 'postgres'}
				<Field
					label={t.settings.server.connectionString}
					hint={t.settings.server.connectionStringHint}
				>
					<input type="text" bind:value={backend.connection_string} placeholder="postgresql://…" />
				</Field>
				<Field label={t.settings.server.maxConnections}>
					<NumberField
						value={backend.max_connections}
						min={1}
						onchange={(v) => v !== '' && (backend.max_connections = v)}
					/>
				</Field>
			{:else}
				<Field label={t.settings.server.maxSize}>
					<NumberField
						value={backend.max_size}
						min={0}
						onchange={(v) => v !== '' && (backend.max_size = v)}
					/>
				</Field>
			{/if}
		</div>
	{/each}
	<button type="button" class="add" onclick={addBackend}>{t.settings.server.addBackend}</button>

	<h3>{t.settings.server.general}</h3>
	<Field label={t.settings.server.dataDirectory}>
		<input type="text" bind:value={draft.data_directory} />
	</Field>
	<label class="check">
		<input type="checkbox" bind:checked={draft.require_postgres_fallback} />
		<span>{t.settings.server.requirePostgres}</span>
	</label>

	<h3>{t.settings.server.cache}</h3>
	<label class="check">
		<input
			type="checkbox"
			class="switch"
			checked={draft.cache != null}
			onchange={(e) => toggleCache(e.currentTarget.checked)}
		/>
		<span>{t.settings.server.enableRedis}</span>
	</label>
	{#if draft.cache != null}
		<Field label={t.settings.server.redisUrl}>
			<input type="text" bind:value={draft.cache.redis_url} />
		</Field>
		<Field label={t.settings.server.ttl}>
			<NumberField
				value={draft.cache.ttl_seconds}
				min={0}
				onchange={(v) => v !== '' && draft.cache && (draft.cache.ttl_seconds = v)}
			/>
		</Field>
		<Field label={t.settings.server.keyPrefix}>
			<input type="text" bind:value={draft.cache.key_prefix} />
		</Field>
	{/if}

	<h3>{t.settings.server.backups}</h3>
	<Field label={t.settings.server.maxBackups} hint={t.settings.server.maxBackupsHint}>
		<NumberField
			value={draft.max_backups}
			min={0}
			onchange={(v) => v !== '' && (draft.max_backups = v)}
		/>
	</Field>
	<p class="hint">{t.settings.server.backupHint}</p>
	<button
		type="button"
		class="add"
		disabled={!configStore.canEditServer || backingUp}
		onclick={backup}
	>
		{backingUp ? t.settings.server.backingUp : t.settings.server.backupNow}
	</button>
</SettingsSection>

<style>
	.backend {
		display: flex;
		flex-direction: column;
		gap: var(--spacing-md);
		padding: var(--spacing-md);
		border: 1px solid var(--color-border-subtle);
		border-radius: var(--radius-md);
	}
	.backend-head {
		display: flex;
		gap: var(--spacing-sm);
		align-items: center;
	}
	.backend-head select {
		width: auto;
		flex: 1 1 auto;
	}
	.remove,
	.add {
		background: none;
		flex: 0 0 auto;
	}
	.add {
		align-self: flex-start;
	}
	.check {
		display: flex;
		align-items: center;
		gap: var(--spacing-sm);
		cursor: pointer;
	}
	.hint {
		margin: 0;
		color: var(--color-text-muted);
		font-size: var(--font-size-xs);
	}
	.check span {
		color: var(--color-text-secondary);
		font-size: var(--font-size-sm);
	}
</style>
