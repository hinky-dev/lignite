// The console's colour theme: follow the system, or pin light or dark. Pure, so it can be tested;
// store.ts keeps the choice and puts it on the page.

export type ThemeChoice = 'system' | 'light' | 'dark';
export const THEMES: ThemeChoice[] = ['system', 'light', 'dark'];
export const THEME_KEY = 'lignite-theme';

/** What a stored value means. Anything unknown, or nothing stored, follows the system. */
export const readTheme = (stored: string | null | undefined): ThemeChoice => (stored === 'light' || stored === 'dark' ? stored : 'system');

/** The theme actually shown for a choice. */
export const shownTheme = (choice: ThemeChoice, systemDark: boolean): 'light' | 'dark' => (choice === 'system' ? (systemDark ? 'dark' : 'light') : choice);

/** What the root element's `data-theme` should be: nothing when following the system, so the stylesheet does. */
export const themeAttribute = (choice: ThemeChoice): 'light' | 'dark' | null => (choice === 'system' ? null : choice);

export const themeName = (choice: ThemeChoice): string => ({ system: 'Follow the system', light: 'Light', dark: 'Dark' })[choice];
