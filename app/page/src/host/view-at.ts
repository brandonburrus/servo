/** The address of a view's frame, which begins with `page` and names the sites for its policy. */
export const viewAt = (page: string) => ({ connect, resources }: { connect: string[]; resources: string[] }) =>
  `${page}?connect=${connect.join()}&resources=${resources.join()}`;
