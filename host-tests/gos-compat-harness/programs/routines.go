package main
import ("fmt";"os";"sync";"time";"runtime")
func main(){ fmt.Println("go on",runtime.GOOS,os.Args[1:]); var wg sync.WaitGroup; c:=make(chan int,10)
 for i:=0;i<10;i++{wg.Add(1);go func(){defer wg.Done();time.Sleep(time.Millisecond);c<-i*i}()}; wg.Wait(); close(c); s:=0; for v:=range c{s+=v}; fmt.Println("sum",s)
 if e:=os.WriteFile("g.txt",[]byte("go file"),0644);e!=nil{fmt.Println(e)}; b,e:=os.ReadFile("g.txt"); fmt.Println(string(b),e)
 var garbage [][]byte; for i:=0;i<200;i++{garbage=append(garbage,make([]byte,100000)); if len(garbage)>20{garbage=nil}}; runtime.GC(); fmt.Println("gc ok")
 defer func(){fmt.Println("recovered:",recover())}(); var p *int; *p=1 }
