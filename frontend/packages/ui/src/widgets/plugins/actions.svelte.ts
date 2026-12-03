import { useApi } from '#lib/api/client.js';
import { t } from '#lib/stores/i18n.svelte.js';
import { configStore } from '#lib/stores/serverConfig.svelte.js';
import { marketplaceStore } from '#lib/stores/marketplace.svelte.js';
import { pluginsStore } from '#lib/stores/plugins.svelte.js';
import { Permission } from '#lib/types/permissions.js';
import type { InstalledPlugin, PluginProblem } from '#lib/types/plugins.js';

export function canInstall(): boolean {
	return configStore.can(Permission.INSTALL_PLUGINS) || configStore.can(Permission.BUILD_PLUGINS);
}

export function problemText(problem: PluginProblem): string {
	return problem.kind === 'api'
		? t.plugins.problems.api({ api: problem.api })
		: t.plugins.problems.broken;
}

export function outOfOrder(plugins: InstalledPlugin[]): Record<string, string> {
	const out: Record<string, string> = {};
	plugins.forEach((plugin, i) => {
		const below = plugins.slice(i + 1).find((p) => plugin.load_after.includes(p.handle));
		if (below) out[plugin.handle] = below.name;
	});
	return out;
}

export async function change(change: () => Promise<unknown>): Promise<string> {
	let error = '';
	try {
		await change();
	} catch (e) {
		error = e instanceof Error ? e.message : String(e);
	}
	await Promise.all([pluginsStore.reload(), marketplaceStore.reload()]);
	return error;
}

/**
 * Installs the marketplace's version of `handle` on the server.
 */
export async function installListed(handle: string): Promise<void> {
	const api = useApi();
	const mine = pluginsStore.plugins.find((p) => p.handle === handle);
	await api.plugins.installListed(handle);
	if (mine?.enabled) await api.plugins.update(handle);
	else await api.plugins.toggle(handle, true);
}
