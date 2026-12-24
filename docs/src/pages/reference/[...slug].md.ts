import type { APIRoute } from 'astro';
import { markdownPaths, markdownResponse } from '../../lib/markdown-pages';

export const getStaticPaths = () => markdownPaths('reference');

export const GET: APIRoute = ({ props }) => markdownResponse(props.entry);
