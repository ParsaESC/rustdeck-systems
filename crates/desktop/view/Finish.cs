using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Collections.Generic;
namespace RustDeck {
public partial class View {
 // The rim and tint are sampled from the current palette. A frozen brush has no rendering loop.
 Dictionary<string,Brush> finishes=new Dictionary<string,Brush>();
 Color Tone(string key,double alpha) {
  Color c=((SolidColorBrush)C(key)).Color;c.A=(byte)Math.Round(c.A*alpha);return c;
 }
 Brush Finish(string key) {
  if(SystemParameters.HighContrast)return C(key=="rim"?"controlEdge":key=="lens"?"selected":"group");
  Brush result;if(finishes.TryGetValue(key,out result))return result;
  var stops=new GradientStopCollection();
  Action<string,double,double> stop=(role,opacity,at)=>stops.Add(new GradientStop(Tone(role,opacity),at));
  bool vertical=false;
  switch(key){
   case "rim":
    stop("ink",dark?.38:.23,0);stop("ink",dark?.13:.08,.33);stop("ink",.05,.72);stop("ink",dark?.2:.12,1);break;
   case "edge":
    stop("ink",dark?.19:.14,0);stop("ink",.07,.2);stop("ink",.04,.7);stop("ink",.12,1);break;
   case "lens":
    vertical=true;stop("ink",dark?.21:.12,0);stop("ink",dark?.128:.082,.18);stop("ink",dark?.093:.055,.86);stop("ink",dark?.15:.1,1);break;
   case "button":
    vertical=true;stop("ink",dark?.122:.075,0);stop("ink",dark?.073:.05,1);break;
   case "search":
    vertical=true;stop("field",.84,0);stop("group",.64,1);break;
   default: return C("group");
  }
  var brush=new LinearGradientBrush(stops,new Point(0,0),new Point(vertical?0:1,1));brush.Freeze();
  return finishes[key]=brush;
 }
 void FinishButton(Button b,string shape){
  bool round=shape=="nav"||shape=="search";
  bool flat=shape=="ghost";
  b.BorderBrush=flat?Brushes.Transparent:Finish(shape=="nav"||shape=="search"?"rim":"edge");
  b.BorderThickness=new Thickness(1);
  b.Resources["radius"]=new CornerRadius(round?16:7);
  if(shape=="search")b.Background=Finish("search");
  if(shape=="nav")b.Background=Finish("lens");
  if(shape=="button")b.Background=Finish("button");
 }
 void BackgroundLight(){
  if(SystemParameters.HighContrast||S(prefs,"material")=="solid"||S(look,"theme")=="black")return;
  // Daylight across the exposed frame. The information area has its own solid fill.
  var amb=new RadialGradientBrush(Tone("muted",dark?.13:.12),Tone("muted",0));
  amb.Center=amb.GradientOrigin=new Point(.02,.015);amb.RadiusX=.6;amb.RadiusY=.9;amb.Freeze();
  root.Children.Add(new Border{Background=amb,IsHitTestVisible=false});
 }
}
}
