import type { IconName } from '../components/Icon.astro';

export const pageIcons: Record<string, IconName> = {
  'start/install': 'package',
  'start/setup-provider': 'plug',
  'start/first-interactive-session': 'square-terminal',
  'start/first-headless-session': 'route',
  'concepts/configuration-and-trust': 'wrench',
  'concepts/plugins': 'layers',
  'concepts/providers-and-models': 'compass',
  'concepts/sessions': 'history',
  'architecture/agent-loop': 'workflow',
  'architecture/compatibility': 'check',
  'architecture/plugin-architecture': 'plug',
  'architecture/protocols': 'scroll-text',
  'reference/cli': 'square-terminal',
  'reference/configuration': 'wrench',
  'reference/plugin-sdk': 'code',
  'reference/session-and-protocol': 'scroll-text',
};
