using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Automation;
using System.Windows.Threading;
using D=System.Collections.Generic.Dictionary<string,object>;
namespace RustDeck {
public partial class View {
 Grid overlay;
 TextBox searchBox;
 StackPanel hits;
 TextBlock searchStatus;
 DispatcherTimer searchTimer;
 volatile int searchSeq;
 List<Button> results=new List<Button>();
 int chosen,remembered;
 string lastQuery,SearchedText;
 IInputElement origin;
 // Instance key of the control that opened the last dismissed layer. A
 // dialog button's own key cannot match a page control after the action it
 // sent renders, so Render falls back to this key for focus restoration.
 string pendingFocusKey;
 void Dismiss(bool focus=true){
  if(overlay==null)return;
  if(origin is FrameworkElement){string key;if(focusKeys.TryGetValue((FrameworkElement)origin,out key))pendingFocusKey=key;}
  if(searchTimer!=null)searchTimer.Stop();
  work.Drop("search");
  UnregisterTree(overlay);
  root.Children.Remove(overlay);overlay=null;frame.IsEnabled=true;searchBox=null;searchStatus=null;hits=null;results.Clear();searchSeq++;
  if(focus&&origin!=null)Keyboard.Focus(origin);origin=null;
  // A close deferred while busy may have been waiting only on this layer.
  if(focus)CheckClosePending();
  // A look/power render deferred behind this layer can run now. It is
  // queued rather than run inline so a replacement layer (search, another
  // dialog) or the action this dismissal is about to send wins first;
  // FlushDeferredRender rechecks overlay/waiting when it runs.
  if(renderDeferred)Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle,new Action(FlushDeferredRender));
 }
 void CancelLayer(){
  if(overlay!=null){
   Dismiss();if(Obj(data,"modal")!=null)Send("cancel");
  }else if(drawer){drawer=false;ResizeView();}
  else if(B(data,"review"))Send("closeReview");
 }
 void Layer(FrameworkElement el,double width,bool search){
  Dismiss(false);origin=Keyboard.FocusedElement;frame.IsEnabled=false;
  overlay=new Grid{Background=SystemParameters.HighContrast?SystemColors.WindowBrush:ColorBrush("#65000000")};
  var box=new Border{Margin=new Thickness(search&&root.ActualWidth<656?0:16),MaxWidth=width,MaxHeight=search?840:620,VerticalAlignment=search?VerticalAlignment.Top:VerticalAlignment.Center,
   Background=C("overlay"),BorderBrush=Finish("rim"),BorderThickness=new Thickness(1),CornerRadius=new CornerRadius(12),Padding=new Thickness(search?12:20),Child=el};
  if(search&&root.ActualWidth>=656)box.Margin=new Thickness(16,48,16,16);
  KeyboardNavigation.SetTabNavigation(overlay,KeyboardNavigationMode.Cycle);
  overlay.Children.Add(box);root.Children.Add(overlay);Fade(box);
  overlay.MouseLeftButtonDown+=(o,e)=>{if(e.OriginalSource==overlay)CancelLayer();};
 }
 void Dialog(string title,string message,IEnumerable<D> buttons,IEnumerable<D> fields){
  // Reading order in the tree (heading, fields, actions) is Tab order
  // in both directions; dock-fill order put the actions first.
  var layout=new Grid();
  layout.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  layout.RowDefinitions.Add(new RowDefinition{Height=new GridLength(1,GridUnitType.Star)});
  layout.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  var head=Txt(title,20,"ink",true);head.Margin=new Thickness(0,0,0,12);layout.Children.Add(head);
  var body=new StackPanel();body.Children.Add(Txt(message));
  FrameworkElement firstField=null;int fieldIndex=0;
  if(fields!=null)foreach(D field in fields){
   body.Children.Add(Txt(S(field,"label"),12,"muted"));
   var control=Field(field,"dialog.field."+fieldIndex++,title);
   if(firstField==null)firstField=control;
   body.Children.Add(control);
  }
  var scroll=Scroll(body);Grid.SetRow(scroll,1);layout.Children.Add(scroll);
  var footer=new WrapPanel{Margin=new Thickness(0,16,0,0),
   HorizontalAlignment=fa?HorizontalAlignment.Left:HorizontalAlignment.Right};Button first=null;
  if(buttons!=null)foreach(D b in buttons){var button=ButtonFor(b,"dialog",title);if(first==null)first=button;footer.Children.Add(button);}
  Grid.SetRow(footer,2);layout.Children.Add(footer);
  Layer(layout,500,false);
  if(firstField!=null)FocusControl(firstField);else if(first!=null)first.Focus();
 }
 void BusyCloseDialog(){
  // Keep an existing layer (search, confirm, modal) rather than replacing
  // it; the deferred close still runs once the queue drains and the layer
  // is dismissed. While applying the root is disabled, so a dialog would
  // be dead; the deferred close simply runs when Apply finishes.
  if(frame==null||overlay!=null||applying)return;
  var buttons=new List<D>{Spec("close",T("Cancel","لغو")),Spec("waitClose",T("Wait and close","صبر و بستن")),Spec("exit",T("Exit now","خروج فوری"))};
  Dialog(T("Finishing current action","در حال پایان عملیات جاری"),
   T("RustDeck is still finishing a change you started. Wait for it to complete before closing, or exit now and abandon it.","راست‌دک هنوز در حال انجام تغییری است که شروع کرده‌اید. پیش از بستن صبر کنید تا تمام شود، یا همین حالا خارج شوید و آن را رها کنید."),
   buttons,null);
 }
 void ExitDialog(){
  var buttons=new List<D>{Spec("close",T("Keep editing","ادامه ویرایش"))};
  if((I(data,"count")>0||fieldEdits.Count>0)&&invalid.Count==0)buttons.Add(Spec("ed:saveDraft",T("Save as profile","ذخیره به‌عنوان پروفایل")));
  buttons.Add(Spec("exit",T("Exit without saving","خروج بدون ذخیره")));
  Dialog(T("Pending changes","تغییرات در انتظار"),T("Your draft has not been applied.","پیش‌نویس شما اعمال نشده است."),buttons,null);
 }
 void Alert(string msg){
  if(frame==null)return;Dialog(T("Check this action","بررسی عملیات"),msg,new[]{Spec("close",T("Close","بستن"))},null);
 }
 void Licenses(){
  string path=Path.Combine(AppDomain.CurrentDomain.BaseDirectory,"NOTICE.md");
  Dialog(T("Licenses","مجوزها"),File.Exists(path)?File.ReadAllText(path):"Vazirmatn  •  SIL OFL 1.1\nrf-glass  •  MIT\nSee NOTICE.md in the repository.",new[]{Spec("close",T("Close","بستن"))},null);
 }
 // Visible status line that is also the search live region: Narrator
 // hears searching/results/selection while focus stays in the box.
 void UpdateSearchStatus(string text,bool assertive=false){
  if(searchStatus==null||text==null)return;
  AutomationProperties.SetLiveSetting(searchStatus,
   assertive?AutomationLiveSetting.Assertive:AutomationLiveSetting.Polite);
  searchStatus.Text=fa?FieldDigits(text):text;
 }
 void OpenSearch(string q){
  if(overlay!=null)Dismiss(false);
  var layout=new Grid();
  layout.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  layout.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  layout.RowDefinitions.Add(new RowDefinition{Height=new GridLength(1,GridUnitType.Star)});
  // Lens, box, close in reading order: Tab goes box -> close -> hits,
  // mirrored visually in RTL, instead of close before the box.
  var input=GridOf(0,-1,0);input.Margin=new Thickness(6,1,2,1);
  var lens=Glyph("\uE721",17);lens.Margin=new Thickness(8,0,12,0);Put(input,lens);
  var box=new TextBox{Text=q,MaxLength=150,MinHeight=36,Background=Brushes.Transparent,Foreground=C("ink"),CaretBrush=C("ink"),BorderThickness=new Thickness(0),FontSize=15*scale,Padding=new Thickness(2,4,6,4),VerticalContentAlignment=VerticalAlignment.Center,FocusVisualStyle=null};
  AutomationProperties.SetName(box,T("Search settings","جست‌وجوی تنظیمات"));
  SetAutomationId(box,"search.input");RegisterFocus(box,"search.input");
  Put(input,box,1);
  Put(input,ButtonFor(Spec("close",T("Close search","بستن جست‌وجو"),"\uE711"),"search"),2);
  var field=new Border{Child=input,CornerRadius=new CornerRadius(8),BorderThickness=new Thickness(2),BorderBrush=C("focus"),Background=Finish("field"),Margin=new Thickness(0,0,0,6)};
  box.GotKeyboardFocus+=delegate{field.BorderBrush=C("focus");};
  box.LostKeyboardFocus+=delegate{field.BorderBrush=C("controlEdge");};
  layout.Children.Add(field);
  searchStatus=Txt("",12,"muted");searchStatus.Margin=new Thickness(10,0,10,6);
  AutomationProperties.SetLiveSetting(searchStatus,AutomationLiveSetting.Polite);
  SetAutomationId(searchStatus,"search.status");
  Grid.SetRow(searchStatus,1);layout.Children.Add(searchStatus);
  hits=new StackPanel();var scroll=Scroll(hits);Grid.SetRow(scroll,2);layout.Children.Add(scroll);
  Layer(layout,580,true);searchBox=box;box.Focus();box.CaretIndex=box.Text.Length;
  // Coalesce typing: only the latest text is sent, and the queue drops
  // any superseded queued search behind the worker's current call.
  searchTimer=Later(140,delegate{if(searchBox==box)Send("search",box.Text);});
  box.TextChanged+=delegate{
   remembered=0;SearchedText=null;
   UpdateSearchStatus(box.Text==""?T("Searching…","در حال جست‌وجو…")
    :String.Format(T("Searching for \u201c{0}\u201d…","در حال جست‌وجوی «{0}»…"),box.Text));
   Restart(searchTimer);
  };
  Send("search",q);
 }
 void SelectHit(int i,bool announce=false){
  if(results.Count==0)return;
  chosen=(i+results.Count)%results.Count;
  for(int n=0;n<results.Count;n++){
   results[n].Background=n==chosen?Finish("lens"):Brushes.Transparent;
   results[n].BorderBrush=n==chosen?Finish("rim"):Brushes.Transparent;
  }
  results[chosen].BringIntoView();
  if(announce)UpdateSearchStatus(AutomationProperties.GetName(results[chosen]));
 }
 void ShowHits(D response){
  if(response==null||searchBox==null||hits==null)return;
  if(S(response,"query")!=searchBox.Text)return;SearchedText=searchBox.Text;
  UnregisterTree(hits);
  hits.Children.Clear();results.Clear();string group="";
  string failure=S(response,"error");
  if(failure!=""){
   var errorText=Txt(failure,13,"error");errorText.Margin=new Thickness(10,20,10,20);hits.Children.Add(errorText);
   UpdateSearchStatus(failure,true);
   return;
  }
  foreach(D hit in Dicts(response,"hits")){
   if(S(hit,"group")!=group){group=S(hit,"group");var h=Txt(group,12,"muted",true);h.Margin=new Thickness(10,8,0,4);hits.Children.Add(h);}
   var row=GridOf(-1,0);
   int itemIndex=results.Count;
   var b=ButtonFor(hit,"search."+itemIndex);
   if(S(hit,"sub")!="")AutomationProperties.SetName(b,S(hit,"label")+" · "+S(hit,"sub"));
   b.HorizontalContentAlignment=HorizontalAlignment.Stretch;b.MinHeight=48;
   var inside=new DockPanel();var g=Glyph(S(hit,"icon"));g.Margin=new Thickness(6,0,14,0);Docked(inside,g,Dock.Left);
   var words=new StackPanel();words.Children.Add(Txt(S(hit,"label"),14,"ink",true));if(S(hit,"sub")!="")words.Children.Add(Txt(S(hit,"sub"),12,"muted"));
   inside.Children.Add(words);b.Content=inside;b.Click+=delegate{lastQuery=S(response,"query");remembered=itemIndex;};
   Put(row,b);
   if(Obj(hit,"pin")!=null)Put(row,ButtonFor(Obj(hit,"pin"),"search."+itemIndex+".pin",S(hit,"label")),1);
   hits.Children.Add(row);results.Add(b);
  }
  string query=S(response,"query");
  if(results.Count==0){
   var msg=Txt(T("No results found","موردی پیدا نشد"));msg.Margin=new Thickness(10,20,10,20);hits.Children.Add(msg);
   var clear=ButtonFor(Spec("close",T("Clear search","پاک کردن")),"search");clear.Click+=delegate{OpenSearch("");};hits.Children.Add(clear);
   UpdateSearchStatus(query==""?T("No results found","موردی پیدا نشد")
    :String.Format(T("No results for \u201c{0}\u201d","برای «{0}» موردی پیدا نشد"),query));
  }else{
   UpdateSearchStatus(query==""
    ?String.Format(T(results.Count==1?"{0} result":"{0} results","{0} نتیجه"),results.Count)
    :String.Format(T(results.Count==1?"{0} result for \u201c{1}\u201d":"{0} results for \u201c{1}\u201d","{0} نتیجه برای «{1}»"),results.Count,query));
  }
  SelectHit(Math.Max(0,remembered));
 }
 void Keys(object sender,KeyEventArgs e){
  if(e.Handled||e.Key==Key.ImeProcessed||e.Key==Key.DeadCharProcessed)return;
  bool ctrl=(Keyboard.Modifiers&ModifierKeys.Control)!=0,alt=(Keyboard.Modifiers&ModifierKeys.Alt)!=0,shift=(Keyboard.Modifiers&ModifierKeys.Shift)!=0;
  Key k=e.Key==Key.System?e.SystemKey:e.Key;
  if(k==Key.Escape&&!(Keyboard.FocusedElement is TextBox&&searchBox==null)&&!(Keyboard.FocusedElement is ComboBox)){CancelLayer();e.Handled=true;return;}
  if(overlay!=null){
   if(searchBox!=null&&searchBox.IsKeyboardFocused){
    if(k==Key.Down||k==Key.Up){SelectHit(chosen+(k==Key.Down?1:-1),true);e.Handled=true;}
    if(k==Key.Enter&&results.Count>0&&SearchedText==searchBox.Text){var b=results[chosen];b.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));e.Handled=true;}
   }
   return;
  }
  if(ctrl&&k==Key.K)OpenSearch("");
  else if(ctrl&&shift&&k==Key.P)OpenSearch(">");
  else if(ctrl&&k==Key.B)ToggleSidebar();
  else if(ctrl&&k==Key.Enter)Send("review");
  else if(ctrl&&k==Key.Z&&!(Keyboard.FocusedElement is TextBox))Send("undoLast");
  else if(alt&&k==Key.Left){if(lastQuery!=null){var q=lastQuery;lastQuery=null;OpenSearch(q);}else Send("back");}
  else if(alt&&k==Key.Right)Send("forward");
  else if(k==Key.F5)Send("refresh");
  else if(k==Key.F6&&regions.Count>0){int i=regions.FindIndex(x=>x.IsKeyboardFocusWithin);FocusControl(regions[(i+(shift?-1:1)+regions.Count)%regions.Count]);}
  else return;
  e.Handled=true;
 }
}
}
