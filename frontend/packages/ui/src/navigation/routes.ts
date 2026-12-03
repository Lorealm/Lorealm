import type { Snowflake } from '#lib/types/core.js';

/** A workspace within the Studio. */
export type StudioSection =
	'realm' | 'characters' | 'lorebooks' | 'templates' | 'tools' | 'modules' | 'personas' | 'widgets';

/** The sections under "You" that live on this device only, never on the account. */
export type ClientSection = 'appearance' | 'editor' | 'inspector' | 'keybinds';

/** Everything about you: the account itself, plus this device's preferences. */
export type UserSection = 'profile' | 'tokenizers' | 'plugins' | ClientSection;

export type ServerSection =
	| 'hosting'
	| 'storage'
	| 'sessions'
	| 'users'
	| 'accounts'
	| 'roles'
	| 'characters'
	| 'tokenizers'
	| 'plugins'
	| 'tasks';

/** The list the Realms view shows. Left out, it is the realms themselves. */
export type RealmsTab = 'blueprints';

/** Stands in for a profile id when the Connections view shows the key manager. */
export const SECRETS = 'secrets';

/** The plugins view shows what's installed unless it's on this tab. */
export type PluginsTab = 'marketplace';

export type Route =
	| { view: 'write' }
	| { view: 'characters' }
	| { view: 'realms'; tab?: RealmsTab; id?: Snowflake }
	| { view: 'connections'; id?: Snowflake | typeof SECRETS }
	| { view: 'studio'; section: StudioSection; id?: Snowflake }
	| { view: 'plugins'; tab?: PluginsTab; id?: string }
	/** A plugin's `tab` slot, by its key. */
	| { view: 'plugin'; id: string }
	| { view: 'settings'; scope: 'user'; section: UserSection; id?: string }
	| { view: 'settings'; scope: 'server'; section: ServerSection };

/** The top-level view a route belongs to. What the nav bar highlights. */
export type ViewName = Route['view'];

/** The views the app itself names, leaving out plugins' own tabs. */
export type BuiltinView = Exclude<ViewName, 'plugin'>;

export const HOME: Route = { view: 'write' };

export function routeKey(route: Route): string {
	switch (route.view) {
		case 'studio':
			return `studio:${route.section}`;
		case 'settings':
			return `settings:${route.scope}:${route.section}`;
		default:
			return route.view;
	}
}

export function routeId(route: Route): string | undefined {
	return 'id' in route ? route.id : undefined;
}

function routeTab(route: Route): string | undefined {
	return route.view === 'realms' || route.view === 'plugins' ? route.tab : undefined;
}

export function sameRoute(a: Route, b: Route): boolean {
	return routeKey(a) === routeKey(b) && routeId(a) === routeId(b) && routeTab(a) === routeTab(b);
}
