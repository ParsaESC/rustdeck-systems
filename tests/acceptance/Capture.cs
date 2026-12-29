// Compiled only by capture.ps1. Exercise real application views without using Apply.
using System;
using System.IO;
using System.Windows;
using System.Windows.Threading;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Collections.Generic;
namespace RustDeck {
public partial class View {
 void Capture(string name){
  root.UpdateLayout();
  if(root.ActualWidth<=0||root.ActualHeight<=0)throw new Exception("Capture "+name+" has no layout size");
  var target=new RenderTargetBitmap((int)root.ActualWidth,(int)root.ActualHeight,96,96,PixelFormats.Pbgra32);
  target.Render(root);var png=new PngBitmapEncoder();png.Frames.Add(BitmapFrame.Create(target));
  using(var output=File.Create(name+".png"))png.Save(output);
  if(new FileInfo(name+".png").Length<=0)throw new Exception("Capture "+name+" is empty");
 }
 void Smoke(){
  var tests=new Queue<Action>();ShowActivated=false;ShowInTaskbar=false;
  Width=1280;Height=800;Left=-30000;Top=10;WindowStartupLocation=WindowStartupLocation.Manual;
  tests.Enqueue(()=>Send("pref:material","0"));
  tests.Enqueue(()=>Send("pref:lang","1"));
  tests.Enqueue(()=>Send("pref:theme","2"));
  tests.Enqueue(()=>Capture("home"));
  tests.Enqueue(()=>Send("nav:controls"));
  tests.Enqueue(()=>{
   if(S(data,"page")!="controls" || !anchors.ContainsKey("mouse.speed") || !anchors.ContainsKey("system.beep") || !anchors.ContainsKey("accessibility.caretWidth"))throw new Exception("Direct control missing");
   Capture("all-controls");
  });
  tests.Enqueue(()=>Send("controlFilter","1"));
  tests.Enqueue(()=>{if(anchors.ContainsKey("audio.volume") || !anchors.ContainsKey("mouse.speed"))throw new Exception("Control filter failed");});
  tests.Enqueue(()=>Send("controlFilter","0"));
  tests.Enqueue(()=>{
   var input=FindFirst<System.Windows.Controls.TextBox>(tags["set:effects.menuDelay"]);
   if(input==null)throw new Exception("Menu delay input missing");
   Send("set:effects.menuDelay",ReadFieldDigits(input.Text)=="175"?"176":"175");
  });
  tests.Enqueue(()=>Send("review"));
  tests.Enqueue(()=>{if(!B(data,"review"))throw new Exception("Expanded setting not reviewable");});
  tests.Enqueue(()=>Send("discard"));
  tests.Enqueue(()=>Send("nav:network"));
  tests.Enqueue(()=>Capture("network"));
  tests.Enqueue(()=>Send("net:1"));
  tests.Enqueue(()=>Send("net:2"));
  tests.Enqueue(()=>{if(plot==null)throw new Exception("Traffic panel missing");foreach(Dictionary<string,object> g in A(data,"groups"))if(S(g,"special")=="chart")StartMeter(S(g,"id"));});
  for(int j=0;j<6;j++)tests.Enqueue(()=>{});tests.Enqueue(()=>Send("net:3"));
  tests.Enqueue(()=>Capture("connection-tests"));
  tests.Enqueue(()=>Send("net:5"));
  tests.Enqueue(()=>Capture("health"));
  tests.Enqueue(()=>Send("net:6"));
  tests.Enqueue(()=>Capture("calculator"));
  tests.Enqueue(()=>Send("net:4"));
  tests.Enqueue(()=>Send("nav:home"));
  tests.Enqueue(()=>Send("template:0"));
  tests.Enqueue(()=>Send("nav:devices"));
  tests.Enqueue(()=>Capture("mouse-review"));
  foreach(int w in new[]{1180,1179,656,655,480,360,1280}){
   int width=w;tests.Enqueue(()=>Width=width);tests.Enqueue(()=>Capture("width-"+width));
  }
  tests.Enqueue(()=>Send("discard"));
  tests.Enqueue(()=>Send("nav:profiles"));
  tests.Enqueue(()=>Capture("profiles"));
  tests.Enqueue(()=>Send("hist:run:qa-conflict"));
  tests.Enqueue(()=>Capture("history-conflict"));
  tests.Enqueue(()=>Send("ed:new"));
  tests.Enqueue(()=>Send("ed:name","QA"));
  tests.Enqueue(()=>Send("ed:add:mouse.speed"));
  tests.Enqueue(()=>Send("ed:save"));
  tests.Enqueue(()=>{if(!anchors.ContainsKey("profile0"))throw new Exception("Profile save failed");});
  foreach(string id in new[]{"history","automations","system","display","audio","network","personalization","apps","accounts","language","gaming","accessibility","privacy","updates","diagnostics","preferences","home"}){
   string route=id;tests.Enqueue(()=>Send("nav:"+route));tests.Enqueue(()=>{if(S(data,"page")!=route)throw new Exception("Navigation failed "+route);});
  }
  tests.Enqueue(()=>Send("nav:profiles"));
  tests.Enqueue(()=>{
   // Index actions carry a list-generation token; send the rendered
   // button's own action string instead of constructing one.
   string action=null;foreach(string key in tags.Keys)if(key.StartsWith("delete:"))action=key;
   if(action==null)throw new Exception("Profile delete action missing");
   Send(action);
  });
  tests.Enqueue(()=>Send("pref:theme","1"));
  tests.Enqueue(()=>Capture("light"));
  tests.Enqueue(()=>Send("pref:lang","2"));
  tests.Enqueue(()=>Capture("home-fa-light"));
  tests.Enqueue(()=>Send("pref:theme","2"));
  tests.Enqueue(()=>Capture("home-fa-dark"));
  tests.Enqueue(()=>Send("nav:network"));
  for(int j=0;j<6;j++)tests.Enqueue(()=>{});tests.Enqueue(()=>Send("net:3"));
  tests.Enqueue(()=>Capture("internet-fa"));
  tests.Enqueue(()=>Send("nav:home"));
  tests.Enqueue(()=>OpenSearch("ماوس"));
  tests.Enqueue(()=>{if(results.Count==0)throw new Exception("No Persian search hits");Capture("search-fa");});
  tests.Enqueue(()=>Dismiss());
  tests.Enqueue(()=>{File.WriteAllText("passed.txt","Completed");forceExit=true;Close();});
  var timer=new DispatcherTimer{Interval=TimeSpan.FromMilliseconds(270)};
  timer.Tick+=delegate{
   if(waiting)return;
   if(!started||error!="")throw new Exception("Could not load view. "+error);
   if(tests.Count==0){timer.Stop();return;}
   File.AppendAllText("steps.log",tests.Count+" "+S(data,"page")+Environment.NewLine);
   tests.Dequeue()();
  };timer.Start();
 }
}
}

