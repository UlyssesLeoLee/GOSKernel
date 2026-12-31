#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
static int cmp(const void*a,const void*b){return *(int*)a-*(int*)b;}
int main(int argc,char**argv){
  printf("hello from C: %d args, pi=%.4f %s %5d|%-5d|%05x %c %lld\n",argc-1,3.14159265,"str",42,42,0xbeef,'z',1234567890123LL);
  for(int i=1;i<argc;i++)printf("  arg %d: %s\n",i,argv[i]);
  int v[8]={5,3,9,1,7,2,8,0}; qsort(v,8,sizeof(int),cmp);
  for(int i=0;i<8;i++)printf("%d ",v[i]); puts("");
  FILE*f=fopen("test.txt","w"); if(!f){perror("fopen");return 2;}
  fprintf(f,"line one\nline two %d\n",7); fclose(f);
  f=fopen("test.txt","r"); char b[64]; while(fgets(b,64,f))printf("read: %s",b); fclose(f);
  char*p=malloc(1000000); memset(p,1,1000000); p=realloc(p,3000000); printf("sum %d\n",p[999999]); free(p);
  printf("name? "); fflush(stdout); if(argc>1&&!strcmp(argv[1],"ask")){ if(fgets(b,64,stdin)){b[strcspn(b,"\n")]=0;printf("hi %s!\n",b);} }
  puts("done"); return 7;
}
