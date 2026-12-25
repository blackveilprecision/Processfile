// detach <command...>: starts it like a daemon, with a double fork and a session of its own
#include <fcntl.h>
#include <unistd.h>
int main(int c, char **v) { if (fork()) _exit(0); setsid(); if (fork()) _exit(0); int n = open("/dev/null", O_RDWR); dup2(n, 0); dup2(n, 1); dup2(n, 2); execvp(v[1], v + 1); _exit(127); }
