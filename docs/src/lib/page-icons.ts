import type { IconName } from '../components/Icon.astro';

export const pageIcons: Record<string, IconName> = {
  'start/install': 'download',
  'start/setup-provider': 'route-arrow-right',
  'start/first-interactive-session': 'square-terminal',
  'concepts/sessions': 'message-square-code',
  'concepts/providers-and-models': 'graph-star',
  'concepts/plugins': 'toy-brick',
  'concepts/configuration-and-trust': 'cog',
  'architecture/agent-loop': 'bot',
  'architecture/session-events': 'square-asterisk',
  'architecture/session-storage': 'file-database',
  'architecture/plugin-architecture': 'toy-brick',
  'reference/cli': 'square-terminal',
  'reference/configuration': 'wrench',
  'reference/plugin-sdk': 'code',
  'reference/session-and-protocol': 'scroll-text',
};
