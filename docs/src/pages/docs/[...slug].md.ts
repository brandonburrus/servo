import type { APIRoute } from 'astro';
import { markdownPaths, markdownResponse } from '../../lib/markdown-pages';

export const getStaticPaths = () => markdownPaths('docs');

export const GET: APIRoute = ({ props }) => markdownResponse(props.entry);
