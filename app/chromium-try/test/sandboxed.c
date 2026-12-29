// sandboxed <pid> <path>: whether macOS has the process in a sandbox, and lets it read the path.
#include <stdio.h>
#include <stdlib.h>
#include <sys/types.h>
int sandbox_check(pid_t pid, const char *operation, int type, ...);
int main(int count, char **words) {
  if (count != 3) return 2;
  pid_t pid = atoi(words[1]);
  int in = sandbox_check(pid, NULL, 0);
  // 1 names a path, and the high bit keeps the question out of the system's log.
  int refused = sandbox_check(pid, "file-read-data", 1 | 0x40000000, words[2]);
  printf("{\"sandboxed\": %s, \"reads\": %s}\n", in ? "true" : "false", refused ? "false" : "true");
}
