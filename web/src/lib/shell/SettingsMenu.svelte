<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The top bar's quick menu: the colour scheme and where the tabs are
  // (also in the settings), and "All settings…". Each choice is kept in
  // this browser only.
  import SunMoonIcon from '@lucide/svelte/icons/sun-moon';
  import SettingsIcon from '@lucide/svelte/icons/settings';
  import SunIcon from '@lucide/svelte/icons/sun';
  import MoonIcon from '@lucide/svelte/icons/moon';
  import * as Menu from '$lib/ui/dropdown-menu';
  import { SCHEME_NAMES, type SchemeChoice, type Theme } from '../theme.svelte';
  import type { Prefs, TabsAt } from './prefs.svelte';

  let { theme, prefs, onsettings, trigger = $bindable(null) }: { theme: Theme; prefs: Prefs; onsettings?: () => void; trigger?: HTMLElement | null } = $props();

  const SchemeIcon = $derived(theme.choice === 'system' ? SunMoonIcon : theme.scheme === 'dark' ? MoonIcon : SunIcon);
</script>

<Menu.Root>
  <Menu.Trigger
    bind:ref={trigger}
    class="inline-flex h-(--control-h) items-center gap-1.5 rounded-md border border-border bg-transparent px-2.5 text-[13px] font-medium text-text-2 hover:bg-surface-2 hover:text-text aria-expanded:bg-surface-2"
    aria-label={`${theme.choice === 'system' ? 'Auto' : SCHEME_NAMES[theme.scheme]}: settings (colour scheme, tabs, all settings)`}
    data-testid="settings-menu"
  >
    <SchemeIcon class="size-4" aria-hidden="true" />
    <span class="max-[1279px]:hidden">{theme.choice === 'system' ? 'Auto' : SCHEME_NAMES[theme.scheme]}</span>
  </Menu.Trigger>
  <Menu.Content align="end" class="w-60" data-testid="settings-content">
    <Menu.Label class="text-xs font-normal text-text-3">Colour scheme</Menu.Label>
    <Menu.RadioGroup value={theme.choice} onValueChange={(v) => theme.set(v as SchemeChoice)}>
      <Menu.RadioItem value="system" data-testid="scheme-system">
        <SunMoonIcon aria-hidden="true" />Follow the system
        <span class="ml-auto pr-1 text-xs text-text-3">{SCHEME_NAMES[theme.system]}</span>
      </Menu.RadioItem>
      <Menu.RadioItem value="light" data-testid="scheme-light"><SunIcon aria-hidden="true" />{SCHEME_NAMES.light} (light)</Menu.RadioItem>
      <Menu.RadioItem value="dark" data-testid="scheme-dark"><MoonIcon aria-hidden="true" />{SCHEME_NAMES.dark} (dark)</Menu.RadioItem>
    </Menu.RadioGroup>
    <Menu.Separator />
    <Menu.Label class="text-xs font-normal text-text-3">Tabs (wider than 900 px)</Menu.Label>
    <Menu.RadioGroup value={prefs.tabs} onValueChange={(v) => prefs.setTabs(v as TabsAt)}>
      <Menu.RadioItem value="left" data-testid="tabs-left">On the left</Menu.RadioItem>
      <Menu.RadioItem value="top" data-testid="tabs-top">Along the top</Menu.RadioItem>
    </Menu.RadioGroup>
    {#if onsettings}
      <Menu.Separator />
      <Menu.Item onSelect={() => onsettings?.()} data-testid="open-settings"><SettingsIcon aria-hidden="true" />All settings…</Menu.Item>
    {/if}
  </Menu.Content>
</Menu.Root>
