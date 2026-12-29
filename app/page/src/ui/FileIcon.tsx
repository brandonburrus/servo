import { Ui } from "./icons";

/** The icon of a file, by its name. */
export const FileIcon = ({ size }: { path: string; size: number }) => <Ui of="file" size={size - 2} color="var(--dim)" />;
