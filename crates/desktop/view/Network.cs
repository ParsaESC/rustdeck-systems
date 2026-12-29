using System;
using System.Collections.Generic;
using System.Linq;
using System.Diagnostics;
using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Shapes;
using System.Windows.Threading;
using D = System.Collections.Generic.Dictionary<string,object>;
namespace RustDeck {
public partial class View {
 DispatcherTimer meter;
 int meterEpoch;
 bool live,reading;
 string meterId;
 long previousRx,previousTx,previousTick;
 List<double> samplesIn=new List<double>(),samplesOut=new List<double>();
 TextBlock rxValue,txValue;
 Canvas plot;
 void StopMeter(){
  live=reading=false;meterEpoch++;if(meter!=null)meter.Stop();meter=null;
 }
 void DrawPlot(){
  if(plot==null||plot.ActualWidth<1)return;
  var w=plot.ActualWidth;var h=plot.ActualHeight;plot.Children.Clear();
  double max=Math.Max(.01,samplesIn.Concat(samplesOut).DefaultIfEmpty(0).Max()*1.14);
  for(int n=0;n<5;n++)plot.Children.Add(new Line{X1=0,X2=w,Y1=h*n/4,Y2=h*n/4,Stroke=Alpha("muted",.15)});
  Action<List<double>,string> render=(values,role)=>{
   if(values.Count==0)return;
   var line=new Polyline{Stroke=C(role),StrokeThickness=2,StrokeLineJoin=PenLineJoin.Round};
   for(int i=0;i<values.Count;i++)line.Points.Add(new Point(w*(60-values.Count+i)/59.0,h-h*values[i]/max));
   var area=new Polygon{Fill=Alpha(role,.09),Points=line.Points.Clone()};area.Points.Add(new Point(w,h));area.Points.Add(new Point(line.Points[0].X,h));
   plot.Children.Add(area);plot.Children.Add(line);
  };
  render(samplesIn,"accent");render(samplesOut,"ok");
 }
 void Sample(){
  if(reading||!live||quitting||WindowState==WindowState.Minimized||!IsVisible)return;
  string id=meterId;int gen=meterEpoch;reading=true;
  work.Add(delegate{
   D result=Call(new{a="counters",v=id});long now=Stopwatch.GetTimestamp();
   Dispatcher.BeginInvoke(new Action(delegate{
    if(quitting||gen!=meterEpoch||!live)return;
    reading=false;
    long rx,tx;
    if(!long.TryParse(S(result,"rx"),out rx)||!long.TryParse(S(result,"tx"),out tx)){
     StopMeter();rxValue.Text=T("Unavailable","نامشخص");txValue.Text="—";return;
    }
    if(previousTick>0&&now>previousTick&&rx>=previousRx&&tx>=previousTx){
     double factor=8.0*Stopwatch.Frequency/(1e6*(now-previousTick));
     Action<List<double>,double,TextBlock> add=(list,rate,text)=>{
      list.Add(rate);if(list.Count>60)list.RemoveAt(0);
      text.Text=FieldDigits(rate.ToString("0.000",CultureInfo.InvariantCulture))+" Mbps";
     };
     add(samplesIn,(rx-previousRx)*factor,rxValue);add(samplesOut,(tx-previousTx)*factor,txValue);DrawPlot();
    }
    previousRx=rx;previousTx=tx;previousTick=now;
   }));
  });
 }
 void StartMeter(string id){
  StopMeter();meterId=id;live=true;previousTick=0;samplesIn.Clear();samplesOut.Clear();
  meter=new DispatcherTimer{Interval=TimeSpan.FromSeconds(1)};meter.Tick+=delegate{Sample();};meter.Start();Sample();
 }
 Border NetworkFrame(UIElement child){
  return new Border{Child=child,Background=glassRunning?Alpha("group",.83):C("group"),CornerRadius=new CornerRadius(10),BorderBrush=Finish("edge"),BorderThickness=new Thickness(1),Padding=new Thickness(18),Margin=new Thickness(0,16,0,0)};
 }
 FrameworkElement Traffic(D g){
  string id=S(g,"id");
  if(id!=meterId){StopMeter();samplesIn.Clear();samplesOut.Clear();}
  var panel=new StackPanel();var top=new DockPanel();
  var b=ButtonFor(Spec("",live?T("Pause","مکث"):T("Start monitoring","شروع پایش")));
  b.IsEnabled=B(g,"online");
  b.Click+=delegate{
    if(live)StopMeter();else StartMeter(id);
    string label=live?T("Pause","مکث"):T("Resume","ادامه");
    b.Content=Txt(label);AutomationProperties.SetName(b,label);
  };
  Docked(top,b,Dock.Right);top.Children.Add(Txt(T("Live traffic","ترافیک لحظه‌ای"),14,"ink",true));panel.Children.Add(top);
  var legend=new WrapPanel{Margin=new Thickness(0,12,0,0)};
  rxValue=Txt("—",16,"accent",true);txValue=Txt("—",16,"ok",true);
  foreach(var v in new[]{rxValue,txValue}){
   var p=new StackPanel{Margin=new Thickness(0,4,22,4)};
   p.Children.Add(Txt(v==rxValue?T("Download","دانلود"):T("Upload","آپلود"),12,"muted"));p.Children.Add(v);legend.Children.Add(p);
   v.FlowDirection=FlowDirection.LeftToRight;
  }
  panel.Children.Add(legend);
  plot=new Canvas{Height=118,Margin=new Thickness(0,10,0,12),ClipToBounds=true,FlowDirection=FlowDirection.LeftToRight};
  plot.SizeChanged+=delegate{DrawPlot();};panel.Children.Add(plot);
  panel.Children.Add(Txt(T("Last 60 samples  ·  Local adapter traffic, including LAN and VPN. No test downloads.","۶۰ نمونهٔ اخیر  ·  ترافیک آداپتور، شامل شبکهٔ محلی و VPN. بدون دانلود آزمایشی."),12,"muted"));
  return NetworkFrame(panel);
 }
 FrameworkElement Connection(D g){
  var dock=new DockPanel();var mark=new Grid{Width=54,Height=54,Margin=new Thickness(0,0,16,0),VerticalAlignment=VerticalAlignment.Center};
  string role=B(g,"online")?"ok":"warning";
  mark.Children.Add(new Ellipse{Fill=Alpha(role,.09),Stroke=Alpha(role,.38),StrokeThickness=1});
  mark.Children.Add(Glyph(S(g,"kind")=="Wi-Fi"?"\uE701":"\uE774",26,role));Docked(dock,mark,Dock.Left);
  var desc=new StackPanel();desc.Children.Add(Txt(S(g,"title"),17,"ink",true));
  var label=S(g,"name")+"  ·  "+S(g,"kind");if(I(g,"signal",-1)>=0)label+="  ·  "+T("Signal ","سیگنال ")+I(g,"signal")+"/5";
  desc.Children.Add(Txt(label,13,"muted"));desc.Children.Add(Txt(S(g,"sub"),12,"muted"));dock.Children.Add(desc);
  return NetworkFrame(dock);
 }
 void Special(StackPanel container,D g){
  switch(S(g,"special")){
   case "tabs":
    var tabs=new WrapPanel{Margin=new Thickness(0,12,0,0)};
    int i=0;
    foreach(object label in A(g,"options")){
     var spec=Spec("net:"+i,label.ToString());spec["ghost"]=true;
     var b=ButtonFor(spec);b.Padding=new Thickness(13,4,13,4);b.Resources["radius"]=new CornerRadius(15);
     if(i==I(g,"active")){
      FinishButton(b,"nav");b.Content=Txt(label.ToString(),14,"accent",true);
      AutomationProperties.SetItemStatus(b,T("Selected","انتخاب شده"));
     }
     tabs.Children.Add(b);i++;
    }
    container.Children.Add(tabs);break;
   case "tests":container.Children.Add(InternetChecks());break;
   case "chart":container.Children.Add(Traffic(g));break;
   case "connection":container.Children.Add(Connection(g));break;
  }
 }
}
}
