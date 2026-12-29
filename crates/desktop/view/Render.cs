using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Automation;
using System.Windows.Input;
using System.Windows.Media;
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
  string restore=current==null?"":current.Tag as string;
  string savedQuery=searchBox==null?null:searchBox.Text;
  D modal=Obj(data,"modal");
  if(overlay!=null)Dismiss(false);
  finishes.Clear();StyleView();
  tags.Clear();anchors.Clear();regions.Clear();submit=null;reviewScroll=null;
  var newFrame=new DockPanel();frame=newFrame;
  Docked(frame,Toolbar(),Dock.Top);
  body=GridOf(248,-1);frame.Children.Add(body);sidebar=Navigation();Put(body,sidebar);
  var surface=new DockPanel();pane=new Border{Child=surface,CornerRadius=new CornerRadius(12),BorderThickness=new Thickness(1),BorderBrush=Finish("edge")};Put(body,pane,1);
  workspace=GridOf(-1,0);content=new DockPanel();Put(workspace,content);
  var main=new StackPanel{MaxWidth=960};
  var header=new WrapPanel{VerticalAlignment=VerticalAlignment.Center,HorizontalAlignment=HorizontalAlignment.Right};
  foreach(D spec in A(data,"actions"))header.Children.Add(ButtonFor(spec));
  var head=GridOf(-1,0);var title=Txt(S(data,"title"),20,"ink",true);
  Put(head,title);Put(head,header,1);
  head.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});head.RowDefinitions.Add(new RowDefinition{Height=GridLength.Auto});
  head.SizeChanged+=(o,e)=>{bool narrow=e.NewSize.Width<520*scale;Grid.SetColumn(header,narrow?0:1);Grid.SetRow(header,narrow?1:0);header.HorizontalAlignment=narrow?HorizontalAlignment.Left:HorizontalAlignment.Right;};
  head.MinHeight=36;main.Children.Add(head);
  var groups=A(data,"groups").Cast<D>().ToList();
  if(!groups.Any(x=>S(x,"special")=="tests"))StopInternetChecks();
  if(!groups.Any(x=>S(x,"special")=="chart"))StopMeter();
  foreach(D g in groups){if(g.ContainsKey("special"))Special(main,g);else Group(main,g);}
  mainScroll=Scroll(main);content.Children.Add(mainScroll);regions.Add(main);
  inspector=null;
  if(B(data,"review")){inspector=Review(Obj(data,"diff"));Put(workspace,inspector,1);regions.Add(inspector);if(!oldReview)Fade(inspector);}
  var bottom=new DockPanel{MinHeight=32,Margin=new Thickness(16,0,10,0)};
  int count=I(data,"count");
  string status=error!=""?error:S(data,"notice");
  if(status=="")status=count>0?String.Format(T(count==1?"{0} pending change":"{0} pending changes","{0} تغییر در انتظار"),count):T("No pending changes","تغییری در انتظار نیست");
  string next=count>0?"review":B(data,"undoable")?"undoLast":"refresh";
  string action=count>0?T("Review changes","مرور تغییرات"):B(data,"undoable")?T("Review undo","مرور بازگشت"):T("Refresh","تازه‌خوانی");
  var specAction=Spec(next,action);specAction["ghost"]=true;
  var act=ButtonFor(specAction);act.Content=Txt(action,12,"muted");act.MinHeight=26;act.Margin=new Thickness(1);act.MaxWidth=160;
  Docked(bottom,act,Dock.Right);regions.Add(act);
  var msg=Txt(status,12,error!=""?"error":count>0?"accent":"muted",count>0);
  msg.MaxHeight=62;msg.ToolTip=status;msg.TextTrimming=TextTrimming.CharacterEllipsis;
  if(count>0){msg.Cursor=Cursors.Hand;msg.MouseLeftButtonUp+=delegate{Send("review");};}
  bottom.Children.Add(msg);
  Docked(surface,new Border{Child=bottom,BorderThickness=new Thickness(0,1,0,0),BorderBrush=C("line")},Dock.Bottom);
  surface.Children.Add(workspace);
  root.Children.Clear();BackgroundLight();root.Children.Add(frame);UpdateWashes(glassRunning);ResizeView();
  if(oldPage!=page)Fade(main);
  previousPage=page;
  Dispatcher.BeginInvoke(DispatcherPriority.Loaded,new Action(delegate{
   if(newFrame!=frame)return;
   sideScroll.ScrollToVerticalOffset(sy);
   if(reviewScroll!=null&&oldReview)reviewScroll.ScrollToVerticalOffset(ry);
   if(offsets.ContainsKey(page))mainScroll.ScrollToVerticalOffset(offsets[page]);
   if(modal!=null){Dialog(S(modal,"title"),S(modal,"message")+(error==""?"":"\n"+error),A(modal,"actions").Cast<D>(),A(modal,"fields").Cast<D>());return;}
   if(savedQuery!=null){OpenSearch(savedQuery);return;}
   if(overlay!=null)return;
   if(inspector!=null&&!oldReview){FocusControl(inspector);return;}
   if(anchors.ContainsKey(focus)){
    var el=anchors[focus];el.BringIntoView();FocusControl(el);
   }else if(restore!=null&&tags.ContainsKey(restore)&&oldPage==page)FocusControl(tags[restore]);
   else if(oldReview&&inspector==null)FocusControl(act);
  }));
 }
 Border Review(D diff){
  var dock=new DockPanel{Margin=new Thickness(18,18,18,14)};
  var top=new DockPanel();var close=ButtonFor(Spec("closeReview",T("Close review","بستن مرور"),"\uE711"));
  Docked(top,close,Dock.Right);top.Children.Add(Txt(T("Review changes","مرور تغییرات"),20,"ink",true));Docked(dock,top,Dock.Top);
  var name=Txt(S(diff,"name"),13,"muted");name.Margin=new Thickness(0,8,0,18);Docked(dock,name,Dock.Top);
  var footer=new StackPanel();
  var note=Txt(T("Nothing has been applied yet.","هنوز هیچ تغییری اعمال نشده است."),12,"muted");note.Margin=new Thickness(0,8,0,8);footer.Children.Add(note);
  var buttons=new WrapPanel();buttons.Children.Add(ButtonFor(Spec("discard",T("Discard","کنار گذاشتن"))));
  submit=ButtonFor(Obj(diff,"apply"));submit.MinWidth=123;buttons.Children.Add(submit);footer.Children.Add(buttons);ValidationChanged();
  Docked(dock,footer,Dock.Bottom);
  var rows=new StackPanel();
  var header=GridOf(-1,70,58);header.Margin=new Thickness(0,0,0,10);
  Put(header,Txt(T("Setting","تنظیم"),12,"muted"));Put(header,Txt(T("Current","فعلی"),12,"muted"),1);Put(header,Txt(T("New","پیشنهاد"),12,"muted"),2);
  rows.Children.Add(header);
  foreach(D r in A(diff,"items")){
   var row=new StackPanel();var line=GridOf(31,-1,70,58);
   var check=Field(Obj(r,"check"),"check");Put(line,check);
   var label=Txt(S(r,"title"),13);label.Margin=new Thickness(3,0,4,0);Put(line,label,1);
   Put(line,Txt(S(r,"old"),13,"muted"),2);Put(line,Txt(S(r,"new"),13,B(r,"risk")?"warning":"accent",true),3);row.Children.Add(line);
   if(S(r,"sub")!=""){var sub=Txt(S(r,"sub"),12,"muted");sub.Margin=new Thickness(31,2,0,0);row.Children.Add(sub);}
   rows.Children.Add(new Border{MinHeight=60,Padding=new Thickness(0,10,0,9),BorderThickness=new Thickness(0,1,0,0),BorderBrush=C("line"),Child=row});
  }
  foreach(object warning in A(diff,"warnings")){var w=Txt(warning.ToString(),12,"warning");w.Margin=new Thickness(0,12,0,0);rows.Children.Add(w);}
  reviewScroll=Scroll(rows);dock.Children.Add(reviewScroll);
  return new Border{Child=dock,BorderBrush=C("line"),BorderThickness=new Thickness(1,0,0,0)};
 }
}
}
