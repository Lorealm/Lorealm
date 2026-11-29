<script lang="ts">
	import ConfirmDelete from '#lib/components/ConfirmDelete.svelte';
	import PopupMenu from '#lib/components/PopupMenu.svelte';
	import { t } from '#lib/stores/i18n.svelte.js';
	import { tooltip } from '../../stores/tooltip.svelte.ts';
	import { useApi } from '#lib/api/client.js';
	import { navigator } from '#lib/navigation/navigator.js';
	import { CONVERSATION_MANAGER_LAYER } from '#lib/keys/commands.js';
	import { keyLayer } from '#lib/keys/layers.svelte.js';
	import { chatStore } from '#lib/stores/chat.svelte.js';
	import { conversationManager } from '#lib/stores/conversationManager.svelte.js';
	import { showApiError } from '#lib/stores/errorActions.js';
	import { exportConversation, importConversation } from '#lib/stores/transfer.js';
	import type { Snowflake } from '#lib/types/core.js';
	import type { ConversationMetadata } from '#lib/types/conversation.js';
	import { Download, Pencil, Trash2, Upload, X } from '@lucide/svelte';
	import { dateTimeMedium, relativeTime } from '#lib/assets/scripts/datetime.js';

	const api = useApi();

	let conversations = $state<ConversationMetadata[]>([]);
	let loading = $state(false);

	async function load(characterId: Snowflake) {
		loading = true;
		try {
			const chats = await api.characters.chats(characterId);
			if (conversationManager.characterId !== characterId) return; // stale
			conversations = [...chats].sort((a, b) => b.updated_at.localeCompare(a.updated_at));
		} catch (e) {
			showApiError(e, { title: t.chat.conversations.loadFailed });
		} finally {
			loading = false;
		}
	}

	$effect(() => {
		const characterId = conversationManager.characterId;
		if (characterId) void load(characterId);
		else conversations = [];
	});

	/** Conversations carry no title of their own yet, so fall back to when it began. */
	function label(meta: ConversationMetadata): string {
		return meta.title ?? dateTimeMedium(meta.created_at) ?? meta.created_at;
	}

	async function open(meta: ConversationMetadata) {
		conversationManager.close();
		navigator.start().write();
		try {
			await chatStore.loadConversation(meta.id);
		} catch (e) {
			showApiError(e, { title: t.chat.conversations.openFailed });
		}
	}

	async function remove(meta: ConversationMetadata) {
		try {
			await chatStore.deleteConversation(meta.id);
		} catch {
			return; // the store already reported it
		}
		conversations = conversations.filter((c) => c.id !== meta.id);
	}

	async function importChat() {
		const characterId = conversationManager.characterId;
		if (!characterId) return;
		if (await importConversation(characterId)) await load(characterId);
	}

	let renaming = $state<Snowflake | null>(null);
	let draft = $state('');

	function startRename(meta: ConversationMetadata) {
		renaming = meta.id;
		draft = meta.title ?? '';
	}

	async function commitRename(meta: ConversationMetadata) {
		if (renaming !== meta.id) return;
		
		renaming = null;
		
		const title = draft.trim() || null;
		if (title === meta.title) return;
		
		try {
			await api.chat.rename(meta.id, title);
			conversations = conversations.map((c) => (c.id === meta.id ? { ...c, title } : c));
		} catch (e) {
			showApiError(e, { title: t.chat.conversations.renameFailed });
		}
	}

	function onRenameKey(e: KeyboardEvent, meta: ConversationMetadata) {
		if (e.key === 'Enter') void commitRename(meta);
		if (e.key === 'Escape') {
			e.stopPropagation();
			renaming = null;
		}
	}

	function focus(node: HTMLInputElement) {
		node.focus();
		node.select();
	}

	function onKey(e: KeyboardEvent) {
		if (e.key === 'Escape') conversationManager.close();
	}
</script>

<svelte:window onkeydown={onKey} />

{#if conversationManager.isOpen}
	<div
		use:keyLayer={{ id: CONVERSATION_MANAGER_LAYER, blocking: true }}
		class="overlay"
		role="presentation"
		onclick={(e) => {
			if (e.target === e.currentTarget) conversationManager.close();
		}}
	>
		<div class="modal" role="dialog" aria-modal="true" aria-label={t.chat.conversations.title}>
			<div class="header">
				<h2>{t.chat.conversations.title}</h2>
				<div class="actions">
					<button
						class="icon-btn"
						{@attach tooltip(t.chat.conversations.import)}
						aria-label={t.chat.conversations.import}
						onclick={importChat}
					>
						<Upload />
					</button>
					<button
						class="icon-btn"
						{@attach tooltip(t.common.close)}
						onclick={() => conversationManager.close()}
					>
						<X />
					</button>
				</div>
			</div>

			<div class="list">
				{#each conversations as meta (meta.id)}
					<div class="row" class:active={meta.id === chatStore.conversationId}>
						{#if renaming === meta.id}
							<input
								class="title-input"
								aria-label={t.chat.conversations.titleLabel}
								placeholder={label(meta)}
								bind:value={draft}
								use:focus
								onkeydown={(e) => onRenameKey(e, meta)}
								onblur={() => commitRename(meta)}
							/>
						{:else}
							<button type="button" class="pick" onclick={() => open(meta)}>
								<span class="name">{label(meta)}</span>
								<span class="meta">
									{t.chat.conversations.messages({ count: meta.length })}
									<span class="dot">·</span>
									{relativeTime(meta.updated_at) ?? ''}
								</span>
							</button>
						{/if}
						<button
							type="button"
							class="icon-btn"
							{@attach tooltip(t.chat.conversations.rename)}
							aria-label={t.chat.conversations.rename}
							onclick={() => startRename(meta)}
						>
							<Pencil size={16} />
						</button>
						<PopupMenu
							title={t.chat.conversations.export}
							placement="down"
							items={[
								{
									label: t.chat.conversations.exportSillyTavern,
									icon: undefined,
									onSelect: () => exportConversation(meta.id, label(meta), 'sillytavern')
								},
								{
									label: t.chat.conversations.exportLorealm,
									icon: undefined,
									onSelect: () => exportConversation(meta.id, label(meta), 'lorealm')
								}
							]}
						>
							{#snippet icon()}<Download size={16} />{/snippet}
						</PopupMenu>
						<ConfirmDelete
							prompt={t.chat.conversations.confirmDelete({ name: label(meta) })}
							onConfirm={() => remove(meta)}
						>
							{#snippet trigger(arm)}
								<button
									type="button"
									class="icon-btn"
									{@attach tooltip(t.chat.conversations.delete)}
									onclick={arm}
								>
									<Trash2 size={16} />
								</button>
							{/snippet}
						</ConfirmDelete>
					</div>
				{:else}
					<div class="empty">
						{loading ? t.chat.conversations.loading : t.chat.conversations.empty}
					</div>
				{/each}
			</div>
		</div>
	</div>
{/if}

<style>
	.overlay {
		position: fixed;
		inset: 0;
		z-index: var(--z-index-modal);
		display: flex;
		align-items: center;
		justify-content: center;
		padding: var(--spacing-xl);
		background: var(--color-overlay-bg);
		-webkit-backdrop-filter: var(--overlay-blur);
		backdrop-filter: var(--overlay-blur);
	}

	.modal {
		display: flex;
		flex-direction: column;
		width: min(520px, 100%);
		max-height: 70vh;
		background: var(--color-bg-modal);
		border: 1px solid var(--color-border-medium);
		border-radius: var(--radius-2xl);
		box-shadow: var(--shadow-xl);
		overflow: hidden;
	}

	.header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--spacing-md);
		padding: var(--spacing-lg);
		border-bottom: 1px solid var(--color-border-subtle);
	}

	.header h2 {
		margin: 0;
	}

	.actions {
		display: flex;
		gap: var(--spacing-xs);
	}

	.title-input {
		flex: 1;
		min-width: 0;
	}

	.list {
		display: flex;
		flex-direction: column;
		gap: var(--spacing-xs);
		padding: var(--spacing-sm);
		overflow-y: auto;
	}

	.row {
		display: flex;
		align-items: center;
		gap: var(--spacing-xs);
		border-radius: var(--radius-md);
	}

	.row:hover {
		background: var(--color-hover);
	}

	.row.active {
		background: var(--color-selected);
	}

	.pick {
		display: flex;
		flex: 1;
		flex-direction: column;
		align-items: flex-start;
		gap: 2px;
		min-width: 0;
		background: transparent;
		text-align: left;
	}

	.name {
		max-width: 100%;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		color: var(--color-text-primary);
	}

	.meta {
		color: var(--color-text-muted);
		font-size: var(--font-size-sm);
	}

	.dot {
		margin: 0 0.35em;
	}

	.icon-btn {
		flex: 0 0 auto;
		justify-content: center;
		align-items: center;
		background-color: transparent;
	}

	.empty {
		padding: var(--spacing-lg);
		text-align: center;
		color: var(--color-text-muted);
	}
</style>
