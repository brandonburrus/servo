import type { IconName } from '../components/Icon.astro';

export const pageIcons: Record<string, IconName> = {
  'start/what-is-servo': 'cog',
  'start/install': 'download',
  'start/setup-provider': 'route-arrow-right',
  'start/first-interactive-session': 'square-terminal',
  'concepts/sessions': 'message-square-code',
  'concepts/providers-and-models': 'graph-star',
  'concepts/plugins': 'toy-brick',
  'concepts/configuration-and-trust': 'settings',
  'architecture/agent-loop': 'bot',
  'architecture/session-events': 'square-asterisk',
  'architecture/session-storage': 'file-database',
  'architecture/plugin-architecture': 'toy-brick',
  'reference/servo': 'file-braces',
  'reference/run': 'file-braces',
  'reference/session': 'file-braces',
  'reference/plugin': 'file-braces',
  'reference/help': 'file-braces',
  'reference/configuration': 'braces',
  'reference/session-and-protocol': 'square-text',
  'reference/plugin-sdk': 'toy-brick',
};
