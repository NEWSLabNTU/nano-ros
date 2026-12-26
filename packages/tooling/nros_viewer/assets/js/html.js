// The one `html` tagged template (htm bound to Preact's h), as play_launch's
// page has it.
import { h } from './vendor/preact.module.js';
import htm from './vendor/htm.module.js';

export const html = htm.bind(h);
