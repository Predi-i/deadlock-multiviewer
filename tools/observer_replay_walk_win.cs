// Test-only: locate real UIA buttons in the packaged engine. Only address its private HWND.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Automation;

public static class DmvPrivateWalk {
    public class Report {
        public bool OK=false; public string Error="", Step="initialize private replay walk";
        public List<string> Steps=new List<string>();
    }
    const uint UOI_NAME=2, WM_MOUSEMOVE=0x200,WM_LBUTTONDOWN=0x201,WM_LBUTTONUP=0x202;
    [StructLayout(LayoutKind.Sequential)] struct Point {public int x,y;}
    [StructLayout(LayoutKind.Sequential)] struct Rect {public int left,top,right,bottom;}
    delegate bool Scan(IntPtr w,IntPtr l);
    [DllImport("user32",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr OpenDesktop(string n,uint f,bool inherit,uint rights);
    [DllImport("user32",SetLastError=true)] static extern bool SetThreadDesktop(IntPtr d);
    [DllImport("user32")] static extern IntPtr GetThreadDesktop(uint tid);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern bool GetUserObjectInformation(IntPtr h,uint i,StringBuilder b,int sz,out int need);
    [DllImport("user32")] static extern bool EnumDesktopWindows(IntPtr d,Scan fn,IntPtr arg);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr w,StringBuilder b,int n);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr w,StringBuilder b,int n);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern bool ScreenToClient(IntPtr w,ref Point p);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w,out Rect r);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr dpi);
    [DllImport("user32",SetLastError=true)] static extern bool PostMessage(IntPtr w,uint m,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern IntPtr GetDlgItem(IntPtr w,int id);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr w,IntPtr after,string cls,string text);
    [DllImport("user32")] static extern bool IsChild(IntPtr w,IntPtr child);
    [DllImport("user32",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr SendMessageTimeout(IntPtr w,uint m,IntPtr wp,string lp,uint f,uint ms,out IntPtr res);
    [DllImport("kernel32",SetLastError=true)] static extern IntPtr OpenProcess(uint a,bool i,int p);
    [DllImport("kernel32")] static extern bool IsProcessInJob(IntPtr p,IntPtr job,out bool member);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr h,uint ms);
    [DllImport("kernel32",CharSet=CharSet.Unicode)] static extern bool QueryFullProcessImageName(IntPtr h,uint f,StringBuilder name,ref int cap);

    class RunState {
        public int Pid; public string Desk,Engine,Demo; public IntPtr Job,Hp,HD,Main; public Report R;
        void Require(bool good,string message){if(!good)throw new InvalidOperationException(message);}
        void State(string s){R.Step=s;}
        void Done(string s){R.Steps.Add(s);}
        bool SameDesktop(uint tid){
            int n;var name=new StringBuilder(160);
            return tid!=0 && GetUserObjectInformation(GetThreadDesktop(tid),UOI_NAME,name,name.Capacity*2,out n)
                && name.ToString()==Desk;
        }
        void Mine(IntPtr w){
            uint p;bool j;
            Require(w!=IntPtr.Zero && WaitForSingleObject(Hp,0)==258 && IsProcessInJob(Hp,Job,out j) && j,
                    "Exact engine is no longer alive in the private job");
            uint t=GetWindowThreadProcessId(w,out p);
            Require(p==Pid && SameDesktop(t),"Windows control no longer belongs to the engine on this private desktop");
        }
        string Cls(IntPtr w){var b=new StringBuilder(100);GetClassName(w,b,b.Capacity);return b.ToString();}
        IntPtr Window(string caption,string cls){
            var wins=new List<IntPtr>();Scan cb=delegate(IntPtr hwnd,IntPtr _){
                uint p;uint t=GetWindowThreadProcessId(hwnd,out p);
                if(p!=Pid || !SameDesktop(t) || !IsWindowVisible(hwnd))return true;
                var text=new StringBuilder(140);
                if(GetWindowText(hwnd,text,text.Capacity)>0 && text.ToString()==caption &&
                   (cls==null || Cls(hwnd)==cls))wins.Add(hwnd);
                return true;};
            Require(EnumDesktopWindows(HD,cb,IntPtr.Zero),"Private desktop enumeration failed");
            Require(wins.Count<=1,"Ambiguous engine window");return wins.Count==1?wins[0]:IntPtr.Zero;
        }
        T Until<T>(Func<T> read,Func<T,bool> ok,int seconds,string failure){
            var timer=Stopwatch.StartNew();
            while(timer.Elapsed.TotalSeconds<seconds){
                Require(WaitForSingleObject(Hp,0)==258,"Own engine exited");
                try{T v=read();if(ok(v))return v;}catch(ElementNotAvailableException){}
                Thread.Sleep(125);
            }
            throw new InvalidOperationException(failure);
        }
        AutomationElement Ui(){Mine(Main);return AutomationElement.FromHandle(Main);}
        AutomationElement Button(string label){
            var q=new AndCondition(new PropertyCondition(AutomationElement.ControlTypeProperty,ControlType.Button),
                                   new PropertyCondition(AutomationElement.NameProperty,label));
            var all=Ui().FindAll(TreeScope.Descendants,q);
            AutomationElement result=null;
            foreach(AutomationElement e in all){
                if(e.Current.ProcessId!=Pid || e.Current.IsOffscreen || e.Current.BoundingRectangle.IsEmpty)continue;
                Require(result==null,"Duplicate visible UIA button: "+label);
                result=e;
            }
            return result;
        }
        void Post(IntPtr w,uint msg,IntPtr wp,IntPtr lp){
            Mine(w);Require(PostMessage(w,msg,wp,lp),"Posting to our own private HWND failed");
        }
        void Click(string label){
            AutomationElement e=Until(()=>Button(label),b=>b!=null,15,"No bounded UIA button: "+label);
            var box=e.Current.BoundingRectangle;var x=box.X+box.Width/2;var y=box.Y+box.Height/2;
            Require(box.Width>=2 && box.Height>=2 && !double.IsNaN(x) && !double.IsNaN(y)
                && !double.IsInfinity(x) && !double.IsInfinity(y),"No valid UIA geometry");
            Require(e.Current.IsEnabled,"UIA button unavailable: "+label);
            var p=new Point{x=checked((int)Math.Floor(x)),y=checked((int)Math.Floor(y))};Rect client;
            Require(ScreenToClient(Main,ref p) && GetClientRect(Main,out client) && p.x>=0 && p.y>=0
                 && p.x<client.right && p.y<client.bottom && p.x<32768 && p.y<32768,"UIA button is outside engine client");
            IntPtr xy=(IntPtr)((p.y<<16)|p.x);
            Post(Main,WM_MOUSEMOVE,IntPtr.Zero,xy);Thread.Sleep(120);
            Post(Main,WM_LBUTTONDOWN,(IntPtr)1,xy);Thread.Sleep(120);Post(Main,WM_LBUTTONUP,IntPtr.Zero,xy);
        }
        void Pick(IntPtr dlg){
            Mine(dlg);
            IntPtr edit=GetDlgItem(dlg,0x480);
            if(edit==IntPtr.Zero || Cls(edit)!="Edit"){
                IntPtr combo=GetDlgItem(dlg,0x47c);
                edit=combo==IntPtr.Zero?IntPtr.Zero:FindWindowEx(combo,IntPtr.Zero,"Edit",null);
                if(edit==IntPtr.Zero && combo!=IntPtr.Zero){
                    IntPtr child=FindWindowEx(combo,IntPtr.Zero,"ComboBox",null);
                    if(child!=IntPtr.Zero)edit=FindWindowEx(child,IntPtr.Zero,"Edit",null);
                }
            }
            IntPtr accept=GetDlgItem(dlg,1);
            Require(edit!=IntPtr.Zero && Cls(edit)=="Edit" && IsChild(dlg,edit)
                  && accept!=IntPtr.Zero && IsChild(dlg,accept),"Standard Open dialog did not have its file edit and Open button");
            Mine(edit);Mine(accept);
            IntPtr r;Require(SendMessageTimeout(edit,0x000C,IntPtr.Zero,Demo,2,2000,out r)!=IntPtr.Zero && r!=IntPtr.Zero,
                             "Could not set the fixture path in the private file dialog");
            Post(dlg,0x111,(IntPtr)1,accept);
        }
        string Names(){
            // Never visit a global root; inspect only this local fixture's engine UI, not the picker.
            var all=Ui().FindAll(TreeScope.Descendants,Condition.TrueCondition);
            Require(all.Count<1000,"Unexpectedly large engine accessibility tree");
            var list=new StringBuilder();
            foreach(AutomationElement e in all){
                var c=e.Current;
                if(c.ProcessId!=Pid || c.IsOffscreen)continue;
                string t=c.Name;
                if(!String.IsNullOrEmpty(t) && t.Length<1024)list.AppendLine(t);
            }
            return list.ToString();
        }
        class Picked {public int Start,End,Pov;public bool Preset;}
        Picked Selection(){
            string text=Names();
            if(text.IndexOf(Path.GetFileName(Demo),StringComparison.Ordinal)<0)return null;
            var span=Regex.Match(text,@"Ticks\s+(\d+)-(\d+)");
            var view=Regex.Match(text,@"\bSIM\s+(?:#(\d+)|(manual POV))");
            if(!span.Success || !view.Success)return null;
            return new Picked{Start=int.Parse(span.Groups[1].Value),End=int.Parse(span.Groups[2].Value),
               Pov=view.Groups[1].Success?int.Parse(view.Groups[1].Value):0,
               Preset=Regex.IsMatch(text,@"Ticks\s+\d+-\d+\s*\|\s*Preset\b")};
        }
        string Which(Picked s){return "ticks "+s.Start+"-"+s.End+", SIM "+(s.Pov==0?"manual":"#"+s.Pov);}
        public void Go(){
            Require(Regex.IsMatch(Desk,@"\ADMV_Bench_[0-9a-f]{32}\z"),"Wrong private desktop name");
            HD=OpenDesktop(Desk,0,false,0xC3); // read/enumerate/create local windows/write objects; NO SWITCHDESKTOP
            Require(HD!=IntPtr.Zero && SetThreadDesktop(HD),"Could not bind isolated worker thread to its private desktop");
            // Per-monitor awareness makes UIA's physical rectangles and Win32 conversion agree.
            Require(SetThreadDpiAwarenessContext((IntPtr)(-4))!=IntPtr.Zero,"Could not make test-thread coordinates DPI-safe");
            Hp=OpenProcess(0x101000,false,Pid);bool member;int cap=32768;var image=new StringBuilder(cap);
            Require(Hp!=IntPtr.Zero && IsProcessInJob(Hp,Job,out member) && member && QueryFullProcessImageName(Hp,0,image,ref cap)
                && String.Equals(Path.GetFullPath(Engine),image.ToString(),StringComparison.OrdinalIgnoreCase),
                "PID/image/job not our packaged engine");
            State("find engine");Main=Until(()=>Window("Deadlock Multiviewer",null),h=>h!=IntPtr.Zero,18,"Private engine window not found");
            Done("exact image, PID, Job and independent desktop match");
            State("actual Open replay button");Click("Open replay\u2026");
            State("actual file chooser");IntPtr dlg=Until(()=>Window("Choose a local replay for Mix","#32770"),h=>h!=IntPtr.Zero,10,
                                                         "Native file picker did not open after UIA-bounded local click");
            Pick(dlg);Done("approved archive sent to native .dem file picker");
            State("actual replay setup");var a=Until(Selection,s=>s!=null,42,"Replay setup did not expose fixture name, range and SIM POV");Done("chosen "+Which(a)+"; preset="+a.Preset);
            if(Path.GetFileName(Demo).Equals("first-visit.dem",StringComparison.OrdinalIgnoreCase)){
                Require(String.Equals(Path.GetFullPath(Demo),@"D:\GitHub2\temp\DMV-Tournament-2027\W2\A\first-visit\first-visit.dem",StringComparison.OrdinalIgnoreCase)
                    && !File.Exists(Path.ChangeExtension(Demo,".dlns.json")) && !a.Preset,
                    "No-preset walkthrough unexpectedly received a saved selection");
                Done("non-numeric filename; no adjacent sidecar; no Preset in actual visible selection");
            }
            State("actual Length");Click("Length");
            var b=Until(Selection,s=>s!=null && s.End-s.Start!=a.End-a.Start && s.Pov==a.Pov,8,
                        "Length did not change displayed duration");Done("Length changed: "+Which(b));
            State("actual Change POV");Click("Change POV");
            var c=Until(Selection,s=>s!=null && s.Start==b.Start && s.End==b.End && s.Pov!=b.Pov,8,
                        "POV did not change on the same displayed section");Done("POV changed: "+Which(c));
            State("actual Play replay");Click("Play replay");
            Until(()=>{string n=Names();return n.IndexOf("Loading the selected section",StringComparison.Ordinal)>=0 ||
                       (Button("Play replay")==null && Button("Open replay\u2026")!=null &&
                        n.IndexOf("Press Play replay to start",StringComparison.Ordinal)<0);},v=>v,18,
                       "Did not observe actual replay loading or departure from its setup");
            Done("Play left setup or showed Loading; engine playback and clean exit require outer smoke");R.Step="";R.OK=true;
        }
        public void Cleanup(){if(Hp!=IntPtr.Zero)CloseHandle(Hp);/* private desk handle dies with this helper */}
    }
    public static Report Run(string desk,int pid,IntPtr job,string engine,string demo){
        var r=new Report();var state=new RunState{R=r,Desk=desk,Pid=pid,Job=job,Engine=engine,Demo=demo};
        var t=new Thread(delegate(){try{state.Go();}catch(Exception e){r.Error=e.Message;}finally{state.Cleanup();}});
        t.IsBackground=true;t.SetApartmentState(ApartmentState.MTA);t.Start();
        if(!t.Join(145000)){r.OK=false;r.Error="Private UIA provider timeout";}return r;
    }
}
