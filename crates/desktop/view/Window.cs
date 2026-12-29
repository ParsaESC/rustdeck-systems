using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using System.Windows.Interop;
using System.IO;
using Microsoft.Win32;
using System.Threading;
using D = System.Collections.Generic.Dictionary<string,object>;
namespace RustDeck {
public partial class View {
 IntPtr hwnd;
 Grid root=new Grid(),body,workspace;
 Border pane,sidebar;
 bool fa,compact,motion=true,dark,quitting,applying,started,forceExit,drawer,rail,small,waiting;
 double scale=1;
 D data=new D(),config,prefs,look;
 Dictionary<string,Brush> brushes=new Dictionary<string,Brush>();
 readonly FontFamily latinFont=new FontFamily("Segoe UI Variable Text, Segoe UI");
 readonly FontFamily persianFont=new FontFamily(new Uri(AppDomain.CurrentDomain.BaseDirectory),"./fonts/#Vazirmatn, Segoe UI");
 string lastFamily;
 FontFamily hostFont;
 Dictionary<string,string> invalid=new Dictionary<string,string>();
 // One worker serializes every core call, but queued work is not all
 // equal: a search the user is waiting on jumps ahead of queued reads and
 // writes (it cannot preempt the call already running), a newer queued
 // search or background read replaces its superseded twin instead of
 // running stale, and ordinary actions keep their FIFO order among
 // themselves so field commits still precede the Save/Review/Apply that
 // captured them. Nothing here drops a normal or mutating action.
 sealed class WorkItem{public int Priority;public string Kind;public Action Run;}
 sealed class WorkQueue{
  readonly List<WorkItem> items=new List<WorkItem>();
  readonly object gate=new object();
  bool completed;
  public void Enqueue(int priority,string kind,Action run){
   lock(gate){
    if(completed)return;
    if(kind!=null)items.RemoveAll(x=>x.Kind==kind);
    items.Add(new WorkItem{Priority=priority,Kind=kind,Run=run});
    System.Threading.Monitor.PulseAll(gate);
   }
  }
  public void Drop(string kind){lock(gate)items.RemoveAll(x=>x.Kind==kind);}
  public void CompleteAdding(){lock(gate){completed=true;items.Clear();System.Threading.Monitor.PulseAll(gate);}}
  public bool Take(out Action run){
   lock(gate){
    while(items.Count==0&&!completed)System.Threading.Monitor.Wait(gate);
    if(items.Count==0){run=null;return false;}
    int best=0;
    for(int i=1;i<items.Count;i++)if(items[i].Priority<items[best].Priority)best=i;
    run=items[best].Run;items.RemoveAt(best);return true;
   }
  }
 }
 readonly WorkQueue work=new WorkQueue();
 Thread worker;
 FileSystemWatcher watch;
 DispatcherTimer refreshTimer,powerTimer,lookTimer;
 string reload="refresh",error="",previousPage="",lastStyle="";
 // Notices belong to the page (and title, so two items sharing a page id
 // do not share one) that produced them. A deferred warning therefore
 // cannot surface on the next page, while Back/Forward to its own page
 // shows it again. Explicit navigation clears the stored notice so the
 // same text arriving fresh on a new page is treated as that page's own.
 string errorScope="",noticeText="",noticeScope="",announcedNotice="";
 bool noticeFresh;
 bool historyRestore;
 readonly Dictionary<string,string> pageFocus=new Dictionary<string,string>();
 // Persistent live region: the visible status line is rebuilt by every
 // render, so Narrator would never see its text change. This element
 // survives renders (Render re-parents the same instance) and carries
 // notice, search-adjacent and background-completion announcements
 // without moving keyboard focus.
 TextBlock announcer;
 int announceSeq;
 void Announce(string text,bool assertive=false){
  if(quitting||String.IsNullOrEmpty(text))return;
  if(announcer==null){
   announcer=new TextBlock{Width=1,Height=1,Opacity=0,IsHitTestVisible=false,
    HorizontalAlignment=HorizontalAlignment.Left,VerticalAlignment=VerticalAlignment.Top};
   AutomationProperties.SetAutomationId(announcer,"status.live");
  }
  if(announcer.Parent==null)root.Children.Add(announcer);
  AutomationProperties.SetLiveSetting(announcer,assertive?AutomationLiveSetting.Assertive:AutomationLiveSetting.Polite);
  int seq=++announceSeq;
  // Clear first so repeating the same message is still a change.
  announcer.Text="";
  Dispatcher.BeginInvoke(DispatcherPriority.Background,new Action(delegate{
   if(!quitting&&seq==announceSeq&&announcer!=null)announcer.Text=text;
  }));
 }
 static string ScopeOf(D d){return S(d,"page")+"\n"+S(d,"title");}
 int sent,seen,busyMutating;
 bool closePending;
 bool renderDeferred;
 string deferredPage="";
 bool deferredReview;
 DispatcherTimer delayedRead;
 bool osFa=CultureInfo.CurrentUICulture.TwoLetterISOLanguageName=="fa";
 string T(string en,string ir){return fa?ir:en;}
 Brush C(string role){Brush b;return role!=null&&brushes.TryGetValue(role,out b)&&b!=null?b:Brushes.Gray;}
 // Bridge colors are validated, never trusted: an invalid token or host
 // palette entry keeps the previous/default brush instead of throwing
 // out of StyleView and taking the whole render with it.
 static readonly Dictionary<string,SolidColorBrush> colorCache=new Dictionary<string,SolidColorBrush>();
 static bool TryColorBrush(string s,out SolidColorBrush brush){
  brush=null;
  if(String.IsNullOrEmpty(s)||s.Length>32)return false;
  s=s.Trim();
  if(colorCache.TryGetValue(s,out brush))return true;
  try{
   object value=ColorConverter.ConvertFromString(s);
   if(!(value is Color))return false;
   brush=new SolidColorBrush((Color)value);brush.Freeze();
   if(colorCache.Count<256)colorCache[s]=brush;
   return true;
  }catch(Exception){brush=null;return false;}
 }
 static SolidColorBrush ColorBrush(string s){
  SolidColorBrush brush;
  return TryColorBrush(s,out brush)?brush:Brushes.Gray;
 }
 Brush Alpha(string id,double a){
  var b=C(id).Clone();b.Opacity=Math.Max(0,Math.Min(1,a));b.Freeze();return b;
 }
 void UpdateWashes(bool glass){
  double surface=Clamp(I(Obj(look,"glass"),"surface",50),0,100)/100.0;
  Func<double,double,double> wash=(mid,full)=>surface<.5?surface*2*mid:mid+(surface*2-1)*(full-mid);
  root.Background=glass?Alpha("frame",dark?wash(.18,.4):wash(.2,.3)):systemBackdrop?Alpha("frame",look==null?.74:1):C("frame");
  if(sidebar!=null)sidebar.Background=glass?Brushes.Transparent:C("sidebar");
  if(pane!=null)pane.Background=glass?Alpha("pane",dark?wash(.22,.45):wash(.35,.5)):C("pane");
 }
 static double Lum(Color c){
  Func<byte,double> f=x=>x<=10?x/3294.6:Math.Pow((x/255.0+.055)/1.055,2.4);
  return f(c.R)*.2126+f(c.G)*.7152+f(c.B)*.0722;
 }
 void StyleView(){
  prefs=Obj(data,"prefs");look=Obj(data,"look");
  fa=B(data,"fa");compact=B(prefs,"compact");motion=!B(prefs,"motion")&&SystemParameters.ClientAreaAnimation;
  string mode=S(prefs,"theme","auto");
  bool follow=mode=="auto"&&look!=null;
  if(mode=="auto")mode=S(look,"theme",S(config,"theme"));
  bool hc=SystemParameters.HighContrast;
  bool systemLight=true;
  try{object light=Registry.GetValue(@"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize","AppsUseLightTheme",1);
   if(light!=null)systemLight=Convert.ToInt32(light,CultureInfo.InvariantCulture)==1;}catch(Exception){}
  dark=mode=="dark"||mode=="black"||(mode=="system"&&!systemLight);
  var colors=Obj(Obj(config,"tokens"),dark?"dark":"light");
  if(colors!=null)foreach(string key in new List<string>(colors.Keys)){
   SolidColorBrush brush;
   if(TryColorBrush(S(colors,key),out brush))brushes[key]=brush;
  }
  brushes["sidebar"]=Brushes.Transparent;
  var pal=Obj(look,"colors");
  string mat=S(prefs,"material","auto");
  if(mat=="auto")mat=S(look,"material","mica");
  if(mode=="black"){mat="solid";brushes["frame"]=Brushes.Black;}
  if(follow&&pal!=null){
   string[] from={"window","sidebar","content","card","text","text_secondary","text_tertiary","border","divider","accent","accent_text","hover","pressed","selection","danger"};
   string[] to={"frame","sidebar","pane","group","ink","muted","quiet","controlEdge","line","accent","onAccent","hover","pressed","selected","error"};
   for(int i=0;i<from.Length;i++){
    string hex=S(pal,from[i]);if(hex.Length!=7&&hex.Length!=9)continue;
    if(hex.Length==9)hex="#"+hex.Substring(7)+hex.Substring(1,6);
    SolidColorBrush brush;
    if(TryColorBrush(hex,out brush))brushes[to[i]]=brush;
   }
   if(mode=="black")brushes["frame"]=Brushes.Black;
  }
  bool useAccent=B(prefs,"accent");
  if(useAccent){
   var c=SystemParameters.WindowGlassColor;c.A=255;
   double l=Lum(c);
   if(Math.Max((l+.05)/.05,1.05/(l+.05))>=4.5){
    brushes["accent"]=new SolidColorBrush(c);brushes["onAccent"]=l>.179?Brushes.Black:Brushes.White;
   }
  }
  if(follow||useAccent){
   // Derive hover and pressed states from the chosen accent. The built-in
   // orange variants may be unreadable with a host's accent text color.
   var baseColor=Tone("accent",1);var text=Tone("onAccent",1);
   var edge=Lum(baseColor)>Lum(text)?Colors.White:Colors.Black;
   brushes["accentHover"]=new SolidColorBrush(Mix(baseColor,edge,.09));
   brushes["accentDown"]=new SolidColorBrush(Mix(baseColor,edge,.16));
  }
  if(hc){
   foreach(string s in new[]{"frame","pane","field","group","overlay","sidebar"})brushes[s]=SystemColors.WindowBrush;
   foreach(string s in new[]{"ink","muted","quiet","line","controlEdge","warning","error","ok","focus"})brushes[s]=SystemColors.WindowTextBrush;
   foreach(string s in new[]{"accent","accentHover","accentDown"})brushes[s]=SystemColors.HighlightBrush;
   brushes["onAccent"]=SystemColors.HighlightTextBrush;
   foreach(string s in new[]{"selected","pressed","hover"})brushes[s]=SystemColors.ControlBrush;
  }
  scale=Clamp(I(look,"text_percent",100),50,200)/100.0;
  try{object percent=Registry.GetValue(@"HKEY_CURRENT_USER\Software\Microsoft\Accessibility","TextScaleFactor",100);
   if(percent!=null&&!(percent is string))
    scale*=Math.Max(1,Math.Min(2.25,Convert.ToDouble(percent,CultureInfo.InvariantCulture)/100.0));
  }catch(Exception){}
  var ff=fa?persianFont:latinFont;
  string host=S(look,"font");
  if(follow&&host!=""&&!fa){
   if(lastFamily!=host){
    lastFamily=host;hostFont=null;
    foreach(var font in Fonts.SystemFontFamilies)
     if(string.Equals(font.Source,host,StringComparison.OrdinalIgnoreCase)){hostFont=font;break;}
   }
   if(hostFont!=null)ff=hostFont;
  }
  // Gradient finishes are derived from the palette; rebuild them only
  // when the palette actually changed, not on every render.
  var signature=new System.Text.StringBuilder();
  signature.Append(dark).Append(hc);
  var roles=new List<string>(brushes.Keys);roles.Sort();
  foreach(string role in roles)signature.Append(role).Append('=').Append(brushes[role]).Append(';');
  if(finishSignature!=signature.ToString()){finishSignature=signature.ToString();finishes.Clear();}
  root.FlowDirection=fa?FlowDirection.RightToLeft:FlowDirection.LeftToRight;
  TextElementFont(ff);
  string style=mat+dark+hc+S(Obj(look,"glass"),"frost")+S(Obj(look,"glass"),"tint")+S(Obj(look,"glass"),"refraction")+S(Obj(look,"glass"),"saturation");
  if(lastStyle!=style){lastStyle=style;SetMaterial(mat,dark,look);}
  UpdateWashes(glassRunning);
 }
 void TextElementFont(FontFamily f){System.Windows.Documents.TextElement.SetFontFamily(root,f);}
 DispatcherTimer Later(int ms,Action callback){
  var timer=new DispatcherTimer{Interval=TimeSpan.FromMilliseconds(ms)};
  timer.Tick+=delegate{timer.Stop();if(!quitting)callback();};return timer;
 }
 void Restart(DispatcherTimer t){t.Stop();t.Start();}
 public View(){
  config=Call(new{a="tokens"});
  Title="RustDeck Systems";MinWidth=320;MinHeight=300;
  Width=Math.Min(1280,SystemParameters.WorkArea.Width);Height=Math.Min(800,SystemParameters.WorkArea.Height);
  WindowStartupLocation=WindowStartupLocation.CenterScreen;UseLayoutRounding=true;
  Content=root;root.PreviewKeyDown+=Keys;root.SizeChanged+=delegate{ResizeView();};
  // Remember the last page control focused on each page (not navigation
  // chrome, not a dialog) so Back/Forward can return focus to it.
  root.GotKeyboardFocus+=delegate{
   if(overlay!=null||previousPage=="")return;
   var el=Keyboard.FocusedElement as FrameworkElement;string key;
   if(el==null||!focusKeys.TryGetValue(el,out key))return;
   if(key.StartsWith("nav:")||key=="back"||key=="forward"||key=="search"||key=="sidebar")return;
   pageFocus[previousPage]=key;
  };
  TextOptions.SetTextFormattingMode(root,TextFormattingMode.Display);
  refreshTimer=Later(220,delegate{if(!applying)Send(reload);reload="audio";});
  powerTimer=Later(5000,delegate{Send("power");});
  lookTimer=Later(150,delegate{Send("look");});
  SourceInitialized+=delegate{
   hwnd=new WindowInteropHelper(this).Handle;
   HwndSource.FromHwnd(hwnd).AddHook(WinEvent);
   worker=new Thread(delegate(){Action queued;while(work.Take(out queued))queued();Call(new{a="stop"});});
   worker.SetApartmentState(ApartmentState.MTA);worker.Name="RustDeck Worker";worker.IsBackground=true;worker.Start();
   string path=S(config,"path");
   if(path.Length>0)try{
    watch=new FileSystemWatcher(Path.GetDirectoryName(path),Path.GetFileName(path));
    FileSystemEventHandler changed=delegate{Dispatcher.BeginInvoke(new Action(delegate{if(!quitting)Restart(lookTimer);}));};
    watch.Created+=changed;watch.Changed+=changed;
    watch.Renamed+=delegate(object sender,RenamedEventArgs e){changed(sender,e);};
    watch.EnableRaisingEvents=true;
   }catch(IOException){}catch(ArgumentException){}
   delayedRead=Later(150,delegate{
    if(started)return;
    var reading=new TextBlock{Text=osFa?"در حال خواندن…":"Reading settings…",Margin=new Thickness(26),FontSize=14,Foreground=SystemColors.WindowTextBrush};
    root.Background=SystemColors.WindowBrush;root.Children.Add(reading);
    var slow=Later(1850,delegate{if(!started)reading.Text=osFa?"خواندن دستگاه‌ها طول کشیده است. برای لغو پنجره را ببندید.":"Device reads are taking longer than usual. Close the window to cancel.";});slow.Start();
   });delayedRead.Start();
   Send("start");
  };
  Activated+=delegate{if(started&&!applying){reload="refresh";Restart(refreshTimer);}};
  Closing+=delegate(object sender,System.ComponentModel.CancelEventArgs e){
   if(forceExit)return;
   // Never abandon a mutating request (or anything queued behind it) by
   // closing over it: defer the close until the queue has drained. Before
   // the first response there is only the initial read, and closing is the
   // documented way to cancel it, so that path stays immediate.
   if(started&&(applying||busyMutating>0||sent>seen)){e.Cancel=true;closePending=true;BusyCloseDialog();return;}
   if(started&&(I(data,"count")>0||invalid.Count>0||fieldEdits.Count>0||waiting)){e.Cancel=true;ExitDialog();}
  };
  Closed+=delegate{
   quitting=true;StopMeter();StopInternetChecks();if(watch!=null)watch.Dispose();StopMaterial();work.CompleteAdding();
   // A normal close only happens once the queue has drained, so waiting for
   // the worker here just waits for its stop handshake. The bounded join is
   // only for an insisted exit (or cancelling the initial read), where the
   // user has explicitly chosen to abandon whatever is still running.
   if(worker!=null){if(forceExit||!started)worker.Join(3500);else worker.Join();}
  };
 }
 IntPtr WinEvent(IntPtr h,int id,IntPtr w,IntPtr l,ref bool handled){
  if(started&&!quitting){
   if(id==0x218)Restart(powerTimer);
   if(id==0x1a||id==0x7e||id==0x31a||id==0x8001){
    if(id!=0x8001){lastStyle="";reload="refresh";}
    else if(w.ToInt64()==1)reload="devices";
    Restart(refreshTimer);
   }
  }return IntPtr.Zero;
 }
 // Action strings are opaque here; classification is by verb token only.
 // Anything not known to be a read, navigation or view-state change is
 // treated as mutating, so a new destructive action is locked by default
 // while a request is waiting instead of acting on a stale list.
 static bool IsMutatingAction(string action){
  if(action==null||action=="")return false;
  if(action=="sidebar"||action=="search"||action=="licenses"||action=="close"||action=="exit"||action=="waitClose"
   ||action=="back"||action=="forward"||action=="start"||action=="refresh"||action=="audio"||action=="devices"
   ||action=="look"||action=="power"||action=="closeReview"||action=="pins"||action=="controls"||action=="sort"
   ||action=="controlFilter")return false;
  if(action.StartsWith("nav:")||action.StartsWith("open:"))return false;
  if(action.StartsWith("net:")&&action!="net:adapter")return false;
  if(action.StartsWith("hist:")&&action!="hist:save")return false;
  return true;
 }
 // Save/Review/Apply must not run ahead of uncommitted field edits.
 static bool NeedsFieldCommit(string action){
  if(action=="apply"||action=="review")return true;
  if(action==null||action.StartsWith("hist:"))return false;
  foreach(string token in action.Split(new char[]{':','.'}))
   if(token.StartsWith("save")||token.StartsWith("review"))return true;
  return false;
 }
 void CheckClosePending(){
  if(!closePending||quitting||applying||busyMutating>0||sent>seen||overlay!=null)return;
  closePending=false;Close();
 }
 // A look/power response is background news (host theme, battery). It must
 // not dismiss a local dialog the user is still deciding on, so while an
 // overlay is open its render is deferred; the response itself is kept in
 // data and rendered once the overlay closes. The page/review state the
 // deferred render compares against is the one still on screen.
 void DeferRender(){
  if(renderDeferred)return;
  renderDeferred=true;deferredPage=previousPage;deferredReview=inspector!=null;
 }
 void FlushDeferredRender(){
  if(!renderDeferred||quitting||applying||waiting||overlay!=null||frame==null)return;
  renderDeferred=false;
  Render(deferredPage,deferredReview);
 }
 // Returns false when the action was not queued (locked while waiting,
 // blocked by an invalid field, applying or quitting) so callers that
 // already changed their own visual state can revert or keep the edit.
 bool Send(string action,string val=""){
  if(quitting||applying)return false;
  bool transient=action=="audio"||action=="refresh"||action=="devices"||action=="look"||action=="power";
  bool mutating=IsMutatingAction(action);
  // One mutating request at a time: a second one would be queued against
  // the list the first one is about to change. Field commits made as part
  // of a Save/Review/Apply batch are the exception; they are captured from
  // the visible fields and queued, in order, ahead of that one action.
  if(waiting&&mutating&&commitBatch==0)return false;
  if(NeedsFieldCommit(action)){
   if(!CommitAllFields()||invalid.Count!=0){ValidationChanged();return false;}
  }
  if(action=="apply"){applying=true;root.IsEnabled=false;}
  if(action=="discard"||action=="clearData"||action=="ed:cancel")ClearFieldEdits();
  bool search=action=="search";
  bool history=action=="back"||action=="forward";
  // A new mutating attempt clears the old warning, but background
  // reads, search and navigation (including Back/Forward) must not:
  // the warning is scoped to its page, so it cannot leak to the next
  // page and returning to its own page shows it again.
  if(mutating){error="";errorScope="";}
  if(search)UpdateSearchStatus(val==""?T("Searching…","در حال جست‌وجو…")
   :String.Format(T("Searching for \u201c{0}\u201d…","در حال جست‌وجوی «{0}»…"),val));
  int seq=search?++searchSeq:++sent;
  if(!search)waiting=true;
  if(mutating)busyMutating++;
  RefreshLock();
  long handle=hwnd.ToInt64();
  // Search first, ordinary actions in order, background reads last and
  // coalesced by kind: a queued refresh/look/power that a newer one
  // supersedes never runs at all. Its sequence number is covered by the
  // newer request, so waiting/busy accounting still settles.
  work.Enqueue(search?0:transient?2:1,search?"search":transient?action:null,delegate{
   if(search&&seq!=searchSeq)return;
   D result;
   try{result=Call(new{a=action,v=val,seq=seq,hwnd=handle,fa=osFa});}
   catch(Exception e){result=new D{{"error",e.Message}};}
   Dispatcher.BeginInvoke(new Action(delegate{
    if(quitting){if(mutating)busyMutating--;return;}
    if(search){if(seq==searchSeq&&searchBox!=null)ShowHits(result);return;}
    if(seq<seen){if(mutating)busyMutating--;RefreshLock();CheckClosePending();return;}
    seen=seq;waiting=seq!=sent;
    if(mutating)busyMutating--;
    if(action=="apply"){applying=false;root.IsEnabled=true;}
    if(result.ContainsKey("error")){
     error=S(result,"error");
     errorScope=error==""?"":result.ContainsKey("page")?ScopeOf(result):ScopeOf(data);
    }
    if(!result.ContainsKey("page")){
     if(!started){delayedRead.Stop();root.Background=Brushes.White;root.Children.Clear();root.Children.Add(new TextBlock{Text=error,TextWrapping=TextWrapping.Wrap,Margin=new Thickness(32)});}
     else if(transient){
      // Background news never replaces a dialog or steals focus; the
      // scoped status line and the live region carry it instead.
      string key=errorScope+"|"+error;
      if(error!=""&&announcedNotice!=key){announcedNotice=key;Announce(error,true);}
     }
     else Alert(error);
     RefreshLock();FlushDeferredRender();CheckClosePending();return;
    }
    started=true;
    if(transient&&(Keyboard.FocusedElement is TextBox||overlay!=null)&&action!="look"&&action!="power"){
     string key=errorScope+"|"+error;
     if(error!=""&&announcedNotice!=key){announcedNotice=key;Announce(error,true);}
     RefreshLock();FlushDeferredRender();CheckClosePending();return;
    }
    if(!transient&&error!=""&&Obj(result,"modal")==null){
     // Capture the warning and its page now. If the user has already
     // moved on (or opened a layer) when this idle callback runs, the
     // dialog must not appear on the next page; the scoped status line
     // still shows it on its own page, including via Back.
     string message=error,scope=errorScope;
     Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle,new Action(delegate{
      if(!quitting&&overlay==null&&ScopeOf(data)==scope)Alert(message);
     }));
    }
    string oldPage=S(data,"page");bool oldReview=B(data,"review");
    data=result;
    historyRestore=history;
    // A notice carried by a fresh action/navigation response belongs to
    // the page it lands on; one repeated by a background or history
    // response is scoped to where it first appeared (see Render).
    noticeFresh=!transient&&!history;
    if((action=="look"||action=="power")&&overlay!=null)DeferRender();
    else if(!waiting||action=="apply"||action=="start")Render(oldPage,oldReview);
    RefreshLock();FlushDeferredRender();CheckClosePending();
   }));
  });
  return true;
 }
}
}
