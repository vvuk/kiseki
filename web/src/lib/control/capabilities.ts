// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What the printer can do (the `capabilities` object, from the loaded
// config's rules). A procedure counts as unavailable only when the daemon
// says so: an older daemon without the object, a missing field, or a config
// that does not load (`null`) all leave the control offered, as before; the
// daemon stays the authority and refuses what it cannot do.
import type { CapabilitiesObj, ConfigObj } from '../api/types';

export type CapabilityName = keyof CapabilitiesObj;

/** Why the procedure is unavailable (the daemon's reason text), or null
 *  when it is available or not known. */
export function capabilityWhy(caps: Partial<CapabilitiesObj> | null | undefined, name: CapabilityName): string | null {
  const c = caps?.[name];
  if (!c || c.available !== false) return null;
  return c.reason ?? 'The printer config does not allow it.';
}

/** Why axis `a` cannot be homed (the config gives it no homing), or null
 *  (it can, or the daemon does not say). */
export function homingWhy(config: Pick<ConfigObj, 'axes'> | null | undefined, a: 'x' | 'y' | 'z'): string | null {
  return config?.axes?.[a]?.homing === null ? `${a.toUpperCase()} has no homing in the config` : null;
}
