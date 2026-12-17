import rawManifest from '../../versions.json';
import { validateManifest, type Manifest } from './versioning';

export const manifest: Manifest = validateManifest(rawManifest as Manifest);
