// Tries a file three times, waiting for a line in between.
#include <stdio.h>

int main(void) {
    for (int i = 0; i < 3; i++) {
        if (i) getchar();
        FILE *f = fopen("note", "w");
        int wrote = f && fputs("text", f) >= 0;
        if (f) fclose(f);
        f = fopen("note", "r");
        char text[9] = "";
        int got = f && fgets(text, 9, f);
        if (f) fclose(f);
        printf("write %d read %d\n", wrote, got);
        fflush(stdout);
    }
}
