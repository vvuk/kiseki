// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Job panel's Upload & Print: a file uploaded, then its job started.
// One per app, not per panel: the print is still due when the user goes to
// another tab, and every Job panel shows the upload and can stop it.
//
// The print is called off for good, and the file kept, when during the
// upload the printer leaves idle (a fault, another job), the link drops or
// this page sends an emergency stop. Idle again is not enough: nobody asked
// for a print since, and another job's part may be on the bed.
import type { App } from '../shell/app.svelte';
import { reasons } from './controls';
import { FilesModel } from './files.svelte';

export class PrintUpload {
  readonly files: FilesModel;
  private panels = 0;

  constructor(private readonly app: App) {
    this.files = new FilesModel(app);
  }

  /** A panel shows it: the file list is followed until the returned call. */
  show(): () => void {
    if (this.panels++ === 0) {
      this.files.forget();
      this.files.start();
    }
    return () => {
      if (--this.panels === 0) this.files.stop();
    };
  }

  /** Upload `file` and start its job, unless the print is called off. */
  async print(file: File): Promise<void> {
    if (this.files.uploading) return;
    const { app } = this;
    let off: string | null = null;
    // The shell's summary: it stays current while a tab switch subscribes
    // again. Null with the link open is "not known", decided at the end.
    const watch = () => {
      if (app.link !== 'open') off ??= 'The connection was lost during the upload';
      else if (app.summary === 'printing' || app.summary === 'paused') off ??= 'Another job ran during the upload';
      else if (app.summary && app.summary !== 'idle') off ??= reasons(null, app.summary).print;
    };
    const detach = app.attach({ change: watch, objects: watch, estop: () => (off ??= 'The emergency stop was pressed during the upload') }, undefined, null);
    try {
      const r = await this.files.upload(file, file.name);
      if (!r) return;
      const no = off ?? reasons(app.problem, app.summary).print;
      if (no) app.refuse('job.start', `${r.name} was uploaded but not started. ${no}`);
      else void app.run('job.start', { file: r.name });
    } finally {
      detach();
    }
  }
}

const all = new WeakMap<App, PrintUpload>();

/** The app's one `PrintUpload`. */
export function printUploadFor(app: App): PrintUpload {
  let p = all.get(app);
  if (!p) all.set(app, (p = new PrintUpload(app)));
  return p;
}
