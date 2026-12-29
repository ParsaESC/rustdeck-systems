using System;
using System.Collections.Generic;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Web.Script.Serialization;
using System.Windows;
using System.IO;
using D = System.Collections.Generic.Dictionary<string,object>;
namespace RustDeck {
public partial class View : Window {
 [UnmanagedFunctionPointer(CallingConvention.Winapi)]
 delegate IntPtr Core([MarshalAs(UnmanagedType.LPWStr)]string data,int count);
 static Core core;
 // The bridge is a trust boundary for rendering: a malformed, truncated or
 // unexpectedly shaped response must degrade to an error notice (or to the
 // caller's defaults below), never throw out of a render. Callers already
 // handle a response with only an "error" entry.
 static D BridgeError(string message){return new D{{"error",message}};}
 // Response cap in UTF-16 code units, matching MAX_RESPONSE_UNITS in
 // runtime.rs, which replaces an oversized response with this same
 // bilingual error before it crosses. The length check below is the
 // second line of defence so the parser never sees a document past
 // its MaxJsonLength and fails with a raw exception message.
 const int MaxResponseUnits=16777216;
 const string ResponseTooLarge="The response was too large to display. The request itself may have completed; check the current state before repeating it. / پاسخ برای نمایش بیش از حد بزرگ بود. ممکن است خود درخواست انجام شده باشد؛ پیش از تکرار، وضعیت فعلی را بررسی کنید.";
 static D Call(object request){
  if(core==null)return BridgeError("Core is unavailable");
  string data;
  try{data=new JavaScriptSerializer(){MaxJsonLength=MaxResponseUnits}.Serialize(request);}
  catch(Exception e){return BridgeError(e.Message);}
  IntPtr p;
  try{p=core(data,data.Length);}
  catch(Exception e){return BridgeError(e.Message);}
  if(p==IntPtr.Zero)return BridgeError("Command too large");
  try{
   string json=Marshal.PtrToStringUni(p);
   if(String.IsNullOrEmpty(json))return BridgeError("Empty response from core");
   if(json.Length>MaxResponseUnits)return BridgeError(ResponseTooLarge);
   var result=new JavaScriptSerializer(){MaxJsonLength=MaxResponseUnits}.Deserialize<D>(json);
   return result??BridgeError("Invalid response from core");
  }catch(Exception e){return BridgeError(e.Message);}
  finally{Marshal.FreeCoTaskMem(p);}
 }
 public static int Run(string addr){
  try{
   AppContext.SetSwitch("Switch.System.Windows.DoNotScaleForDpiChanges",false);
   core=(Core)Marshal.GetDelegateForFunctionPointer(new IntPtr(long.Parse(addr)),typeof(Core));
   var application=new Application();
   var view=new View();
   #if ACCEPTANCE
   view.Smoke();
#endif
   return application.Run(view);
  }catch(Exception e){
#if ACCEPTANCE
    File.WriteAllText("failure.txt",e.ToString());
#else
    MessageBox.Show(e.ToString(),"RustDeck Systems");
#endif
    return 1;}
 }
 // Scalar accessors. Only JSON scalars become text/numbers/booleans; a
 // nested object or array where a scalar was expected yields the default
 // instead of a type name or a cast failure. Numbers are read invariantly
 // so a host locale cannot change their meaning.
 static string S(D d,string key,string def=""){
  object x;
  if(d==null||!d.TryGetValue(key,out x)||x==null)return def;
  if(x is string)return (string)x;
  if(x is bool)return (bool)x?"True":"False";
  var convertible=x as IConvertible;
  return convertible!=null?convertible.ToString(CultureInfo.InvariantCulture):def;
 }
 static bool B(D d,string key){
  object x;
  if(d==null||!d.TryGetValue(key,out x)||x==null)return false;
  if(x is bool)return (bool)x;
  string text=x as string;
  if(text!=null){
   if(String.Equals(text,"true",StringComparison.OrdinalIgnoreCase))return true;
   double parsed;
   return Double.TryParse(text,NumberStyles.Float,CultureInfo.InvariantCulture,out parsed)&&parsed!=0;
  }
  var convertible=x as IConvertible;
  if(convertible==null)return false;
  try{return convertible.ToDouble(CultureInfo.InvariantCulture)!=0;}catch(Exception){return false;}
 }
 static D Obj(D d,string key){
  object x;
  return d!=null&&d.TryGetValue(key,out x)?x as D:null;
 }
 static object[] A(D d,string key){
  object x;
  if(d==null||!d.TryGetValue(key,out x)||x==null)return new object[0];
  var list=x as System.Collections.IList;
  if(list==null)return new object[]{x};
  var values=new object[list.Count];list.CopyTo(values,0);return values;
 }
 // Object lists (rows, actions, hits): entries that are not objects are
 // skipped rather than failing the whole render on a cast.
 static List<D> Dicts(D d,string key){
  var result=new List<D>();
  foreach(object item in A(d,key)){var dict=item as D;if(dict!=null)result.Add(dict);}
  return result;
 }
 static List<string> Strings(D d,string key){
  var result=new List<string>();
  foreach(object item in A(d,key)){
   if(item==null)continue;
   if(item is string)result.Add((string)item);
   else{var convertible=item as IConvertible;if(convertible!=null)result.Add(convertible.ToString(CultureInfo.InvariantCulture));}
  }
  return result;
 }
 static int I(D d,string key,int def=0){
  object x;
  if(d==null||!d.TryGetValue(key,out x)||x==null)return def;
  double n;
  var convertible=x as IConvertible;
  if(x is bool||convertible==null)return def;
  try{n=convertible.ToDouble(CultureInfo.InvariantCulture);}
  catch(Exception){return def;}
  if(Double.IsNaN(n)||Double.IsInfinity(n))return def;
  if(n>Int32.MaxValue)return Int32.MaxValue;
  if(n<Int32.MinValue)return Int32.MinValue;
  return (int)n;
 }
 static int Clamp(int value,int min,int max){return Math.Max(min,Math.Min(max,value));}
}
}
