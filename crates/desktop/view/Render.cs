using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Documents;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using D = System.Collections.Generic.Dictionary<string,object>;
namespace RustDeck {
public partial class View {
 static T FindFirst<T>(DependencyObject v) where T:DependencyObject{
  if(v is T)return (T)v;
  for(int i=0;i<VisualTreeHelper.GetChildrenCount(v);i++){var next=FindFirst<T>(VisualTreeHelper.GetChild(v,i));if(next!=null)return next;}
  return null;
 }
 void FocusControl(FrameworkElement el){
  if(el==null||!el.IsVisible||!el.IsEnabled)return;
  if(!el.Focusable)el.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));else el.Focus();
 }
 void Fade(FrameworkElement el){
  if(motion)el.BeginAnimation(OpacityProperty,new DoubleAnimation(.45,1,TimeSpan.FromMilliseconds(175)){FillBehavior=FillBehavior.Stop, EasingFunction=new QuadraticEase{EasingMode=EasingMode.EaseOut}});
 }
 void Render(string oldPage,bool oldReview){
  string page=S(data,"page"),focus=S(data,"focus");
  double sy=sideScroll==null?0:sideScroll.VerticalOffset,ry=reviewScroll==null?0:reviewScroll.VerticalOffset;
  if(mainScroll!=null)offsets[previousPage]=mainScroll.VerticalOffset;
  var current=Keyboard.FocusedElement as FrameworkElement;
  // Restore by instance key, not action. While a local dialog is open the
  // control focus should return to is the one that opened it, so its key
  // wins over the dialog button that happens to be focused now.
  string restore=null;
  if(overlay!=null&&origin is FrameworkElement)focusKeys.TryGetValue((FrameworkElement)origin,out restore);
  if(restore==null&&current!=null)focusKeys.TryGetValue(current,out restore);
  string fallbackFocus=pendingFocusKey;pendingFocusKey=null;
  bool history=historyRestore;historyRestore=false;
  bool freshNotice=noticeFresh;noticeFresh=false;
  if(restore!=null&&previousPage!=""&&oldPage==page)pageFocus[previousPage]=restore;
  string savedQuery=searchBox==null?null:searchBox.Text;
  D modal=Obj(data,"modal");
  // This render uses the latest response, so it supersedes any look/power
  // render deferred while a dialog was open. Clear before Dismiss so the
  // dismissal does not schedule that stale render again.
  renderDeferred=false;
  if(overlay!=null)Dismiss(false);
  StyleView();
  tags.Clear();focusKeys.Clear();focusBaseKeys.Clear();focusCounts.Clear();
  automationCounts.Clear();automationBaseIds.Clear();
  anchors.Clear();regions.Clear();submit=null;reviewScroll=null;
  mutatingControls.Clear();lockedState.Clear();visibleFields.Clear();
  // Unfinished edits survive a background refresh of the same page, but
  // row ids are reused between pages/items, so leaving the page drops
  // them rather than letting one item's text appear on another.
  if(oldPage!=""&&oldPage!=page){fieldEdits.Clear();invalid.Clear();}
  var newFrame=new DockPanel();frame=newFrame;
  Docked(frame,Toolbar(),Dock.Top);
  body=GridOf(248,-1);frame.Children.Add(body);sidebar=Navigation();Put(body,sidebar);
  // Grid rows, added in reading order, so Tab reaches the workspace
  // before the status bar in both directions (dock-fill order would
  // put the status action first).
  var surface=new Grid();surface.RowDefinitions.Add(new RowDefinition{Height=new GridLength(1,GridUnitType.Star)});
  surface.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  pane=new Border{Child=surface,CornerRadius=new CornerRadius(12),BorderThickness=new Thickness(1),BorderBrush=Finish("edge")};Put(body,pane,1);
  workspace=GridOf(-1,0);content=new DockPanel();Put(workspace,content);
  var main=new StackPanel{MaxWidth=960};
  var header=new WrapPanel{VerticalAlignment=VerticalAlignment.Center,HorizontalAlignment=HorizontalAlignment.Right};
  foreach(D spec in Dicts(data,"actions"))header.Children.Add(ButtonFor(spec));
  var head=GridOf(-1,0);var title=Txt(S(data,"title"),20,"ink",true);
  var heading=new DockPanel{VerticalAlignment=VerticalAlignment.Center,Margin=new Thickness(0,0,10,0)};
  if(page=="home")Docked(heading,Brand(),Dock.Left);
  heading.Children.Add(title);
  heading.Measure(new Size(double.PositiveInfinity,double.PositiveInfinity));
  header.Measure(new Size(double.PositiveInfinity,double.PositiveInfinity));
  double headWidth=heading.DesiredSize.Width+header.DesiredSize.Width+18;
  Put(head,heading);Put(head,header,1);
  head.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});head.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  Action<double> sizeHead=w=>{
   bool narrow=w<headWidth;
   Grid.SetColumn(header,narrow?0:1);Grid.SetRow(header,narrow?1:0);
   header.HorizontalAlignment=narrow?(fa?HorizontalAlignment.Right:HorizontalAlignment.Left)
    :(fa?HorizontalAlignment.Left:HorizontalAlignment.Right);
   header.Margin=new Thickness(0,narrow&&header.Children.Count>0?8:0,0,0);
   header.MaxWidth=Math.Max(100,w);
  };
  sizeHead(0);head.SizeChanged+=(o,e)=>sizeHead(e.NewSize.Width);
  head.MinHeight=36;main.Children.Add(head);
  var groups=Dicts(data,"groups");
  if(!groups.Any(x=>S(x,"special")=="tests"))StopInternetChecks();
  if(!groups.Any(x=>S(x,"special")=="chart"))StopMeter();
  foreach(D g in groups){if(g.ContainsKey("special"))Special(main,g);else Group(main,g);}
  mainScroll=Scroll(main);content.Children.Add(mainScroll);regions.Add(main);
  inspector=null;
  if(B(data,"review")){inspector=Review(Obj(data,"diff"));Put(workspace,inspector,1);regions.Add(inspector);if(!oldReview)Fade(inspector);}
  PruneInvalid();ValidationChanged();
  var bottom=GridOf(0,-1,0);bottom.MinHeight=32;bottom.Margin=new Thickness(16,0,10,0);
  int count=Math.Max(0,I(data,"count"));
  string scope=ScopeOf(data);
  bool scopedError=error!=""&&(errorScope==""||errorScope==scope);
  string rawNotice=S(data,"notice"),notice="";
  if(rawNotice!=""){
   // The same notice text repeated by a background/history response on
   // a different page is deferred news, not that page's notice. A fresh
   // action response carrying it on its landing page is that page's own.
   if(freshNotice||rawNotice!=noticeText||noticeScope==""||noticeScope==scope){
    notice=rawNotice;noticeText=rawNotice;noticeScope=scope;
   }
  }else if(history&&noticeText!=""&&noticeScope==scope){
   // Back/Forward restores the page's notice even when the history
   // response itself does not repeat it.
   notice=noticeText;
  }else if(!history){noticeText="";noticeScope="";}
  string status=scopedError?error:notice;
  if(status!=""){
   string key=scope+"|"+status;
   if(announcedNotice!=key){announcedNotice=key;if(modal==null)Announce(status,scopedError);}
  }else if(error==""&&rawNotice=="")announcedNotice="";
  if(status=="")status=count>0?String.Format(T(count==1?"{0} pending change":"{0} pending changes","{0} تغییر در انتظار"),count):T("No pending changes","تغییری در انتظار نیست");
  string next=count>0?"review":B(data,"undoable")?"undoLast":"refresh";
  string action=count>0?T("Review changes","مرور تغییرات"):B(data,"undoable")?T("Review undo","مرور بازگشت"):T("Refresh","تازه‌خوانی");
  var specAction=Spec(next,action);specAction["ghost"]=true;
  var act=ButtonFor(specAction);
  var nextAction=new DockPanel();
  var symbol=Glyph(next=="refresh"?"\uE72C":next=="undoLast"?"\uE7A7":"\uE8FD",13,count>0?"accent":"muted");
  symbol.Margin=new Thickness(0,0,7,0);Docked(nextAction,symbol,Dock.Left);
  nextAction.Children.Add(Txt(action,12,count>0?"accent":"muted",count>0));
  act.Content=nextAction;act.MinHeight=26;act.Margin=new Thickness(1);act.MaxWidth=160;
  regions.Add(act);
  var msg=Txt(status,12,scopedError?"error":count>0?"accent":"muted",count>0);
  msg.MaxHeight=62;msg.ToolTip=status;msg.TextTrimming=TextTrimming.CharacterEllipsis;
  AutomationProperties.SetLiveSetting(msg,scopedError?AutomationLiveSetting.Assertive:AutomationLiveSetting.Polite);
  SetAutomationId(msg,"status.message");
  if(count>0){msg.Cursor=Cursors.Hand;msg.MouseLeftButtonUp+=delegate{Send("review");};}
  var stateGlyph=Glyph(scopedError?"\uE783":count>0?"\uE70F":"\uE73E",13,scopedError?"error":count>0?"accent":"muted");
  stateGlyph.Margin=new Thickness(0,0,8,0);
  Put(bottom,stateGlyph);Put(bottom,msg,1);Put(bottom,act,2);
  surface.Children.Add(workspace);
  var statusBar=new Border{Child=bottom,BorderThickness=new Thickness(0,1,0,0),BorderBrush=C("line")};
  Grid.SetRow(statusBar,1);surface.Children.Add(statusBar);
  root.Children.Clear();BackgroundLight();root.Children.Add(frame);
  if(announcer!=null)root.Children.Add(announcer);
  UpdateWashes(glassRunning);ResizeView();
  if(oldPage!=page)Fade(main);
  previousPage=page;
  Dispatcher.BeginInvoke(DispatcherPriority.Loaded,new Action(delegate{
   if(newFrame!=frame)return;
   sideScroll.ScrollToVerticalOffset(sy);
   if(reviewScroll!=null&&oldReview)reviewScroll.ScrollToVerticalOffset(ry);
   if(offsets.ContainsKey(page))mainScroll.ScrollToVerticalOffset(offsets[page]);
   if(modal!=null){Dialog(S(modal,"title"),S(modal,"message")+(scopedError?"\n"+error:""),Dicts(modal,"actions"),Dicts(modal,"fields"));return;}
   if(savedQuery!=null){OpenSearch(savedQuery);return;}
   if(overlay!=null)return;
   if(inspector!=null&&!oldReview){FocusControl(inspector);return;}
   if(anchors.ContainsKey(focus)){
    var el=anchors[focus];el.BringIntoView();FocusControl(el);
   }else if(history&&pageFocus.ContainsKey(page)&&tags.ContainsKey(pageFocus[page]))FocusControl(tags[pageFocus[page]]);
   else if(restore!=null&&tags.ContainsKey(restore)&&oldPage==page)FocusControl(tags[restore]);
   else if(fallbackFocus!=null&&tags.ContainsKey(fallbackFocus)&&oldPage==page)FocusControl(tags[fallbackFocus]);
   else if(oldReview&&inspector==null)FocusControl(act);
  }));
 }
 Border Review(D diff){
  if(diff==null)diff=new D();
  // Rows in reading order: heading, name, items, then footer actions,
  // so Tab does not reach Discard/Apply before the item checks.
  var dock=new Grid{Margin=new Thickness(18,18,18,14)};
  dock.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  dock.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  dock.RowDefinitions.Add(new RowDefinition{Height=new GridLength(1,GridUnitType.Star)});
  dock.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  var top=new DockPanel();var close=ButtonFor(Spec("closeReview",T("Close review","بستن مرور"),"\uE711"),"",S(diff,"name"));
  Docked(top,close,Dock.Right);top.Children.Add(Txt(T("Review changes","مرور تغییرات"),20,"ink",true));dock.Children.Add(top);
  var name=Txt(S(diff,"name"),13,"muted");name.Margin=new Thickness(0,8,0,18);
  Grid.SetRow(name,1);dock.Children.Add(name);
  var footer=new StackPanel();
  var note=Txt(T("Nothing has been applied yet.","هنوز هیچ تغییری اعمال نشده است."),12,"muted");note.Margin=new Thickness(0,8,0,8);footer.Children.Add(note);
  var buttons=new WrapPanel{HorizontalAlignment=fa?HorizontalAlignment.Right:HorizontalAlignment.Left};
  buttons.Children.Add(ButtonFor(Spec("discard",T("Discard","کنار گذاشتن")),"",S(diff,"name")));
  submit=ButtonFor(Obj(diff,"apply"),"",S(diff,"name"));submit.MinWidth=123;buttons.Children.Add(submit);footer.Children.Add(buttons);ValidationChanged();
  var rows=new StackPanel();
  var comparisons=new List<Action<bool>>();
  var header=GridOf(-1,70,58);header.Margin=new Thickness(0,0,0,10);
  Put(header,Txt(T("Setting","تنظیم"),12,"muted"));Put(header,Txt(T("Current","فعلی"),12,"muted"),1);Put(header,Txt(T("New","پیشنهاد"),12,"muted"),2);
  rows.Children.Add(header);
  int itemIndex=0;
  foreach(D r in Dicts(diff,"items")){
   var row=new StackPanel();var line=GridOf(31,-1,70,58);
   var check=Field(Obj(r,"check"),"review."+itemIndex++,S(r,"title"));Put(line,check);
   var label=Txt(S(r,"title"),13);label.Margin=new Thickness(3,0,4,0);Put(line,label,1);
   var before=Txt(S(r,"old"),13,"muted");
   var after=Txt(S(r,"new"),13,B(r,"risk")?"warning":"accent",true);
   Typography.SetNumeralAlignment(before,FontNumeralAlignment.Tabular);
   Typography.SetNumeralAlignment(after,FontNumeralAlignment.Tabular);
   Put(line,before,2);Put(line,after,3);row.Children.Add(line);
   var pair=GridOf(-1,-1);pair.Margin=new Thickness(31,4,0,0);
   pair.Visibility=Visibility.Collapsed;row.Children.Add(pair);
   var oldValue=new StackPanel();var newValue=new StackPanel();Put(pair,oldValue);Put(pair,newValue,1);
   oldValue.Children.Add(Txt(T("Current","فعلی"),12,"muted"));newValue.Children.Add(Txt(T("New","پیشنهاد"),12,"muted"));
   comparisons.Add(tight=>{
    if(tight){
     line.Children.Remove(before);line.Children.Remove(after);
     oldValue.Children.Add(before);newValue.Children.Add(after);
    }else{
     oldValue.Children.Remove(before);newValue.Children.Remove(after);
     Put(line,before,2);Put(line,after,3);
    }
    Grid.SetColumnSpan(label,tight?3:1);
    pair.Visibility=tight?Visibility.Visible:Visibility.Collapsed;
   });
   if(S(r,"sub")!=""){var sub=Txt(S(r,"sub"),12,"muted");sub.Margin=new Thickness(31,2,0,0);row.Children.Add(sub);}
   rows.Children.Add(new Border{MinHeight=60,Padding=new Thickness(0,10,0,9),BorderThickness=new Thickness(0,1,0,0),BorderBrush=C("line"),Child=row});
  }
  foreach(string warning in Strings(diff,"warnings")){var w=Txt(warning,12,"warning");w.Margin=new Thickness(0,12,0,0);rows.Children.Add(w);}
  bool isTight=false;
  Action adapt=()=>{
   bool tight=ActualWidth<480||rows.ActualWidth<262*scale;
   if(isTight==tight)return;
   isTight=tight;header.Visibility=tight?Visibility.Collapsed:Visibility.Visible;
   foreach(var swap in comparisons)swap(tight);
  };
  rows.SizeChanged+=(o,e)=>adapt();
  reviewScroll=Scroll(rows);Grid.SetRow(reviewScroll,2);dock.Children.Add(reviewScroll);
  Grid.SetRow(footer,3);dock.Children.Add(footer);
  return new Border{Child=dock,BorderBrush=C("line"),BorderThickness=new Thickness(1,0,0,0)};
 }
}
}
