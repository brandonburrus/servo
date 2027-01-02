/** The address of a canvas's frame, whose policy lets its page load from `sites` and send there, or nothing without any. */
export const frameAt = (page: string, sites: string[] = []) => (sites.length ? viewAt(page)({ connect: reached(sites), resources: sites.map((it) => `https://${it}`) }) : page);
/** What a page with these sites may ask for a connection to. */
export const reached = (sites: string[]) => sites.flatMap((it) => [`https://${it}`, `wss://${it}`]);

/** The address of a view's frame, which begins with `page` and names the sites for its policy. */
export const viewAt = (page: string) => ({ connect, resources }: { connect: string[]; resources: string[] }) =>
  `${page}?connect=${connect.join()}&resources=${resources.join()}`;
