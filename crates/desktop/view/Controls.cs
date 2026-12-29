using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;
using D = System.Collections.Generic.Dictionary<string, object>;

namespace RustDeck {
public partial class View {
    // All markup is a fixed application literal. Settings, add-on files, and
    // user-entered names flow only through WPF values, never through this parser.
    readonly Dictionary<string,ControlTemplate> fieldTemplates = new Dictionary<string,ControlTemplate>();
    readonly Dictionary<string,string> fieldEdits = new Dictionary<string,string>();
    // Every visible editable field, in render order. Save/Review/Apply
    // commit all of them, not just the last one that had focus, so an edit
    // in a field the user tabbed away from cannot be left behind (or, with
    // reusable row ids, surface later on a different item). Unfinished
    // edits stay in fieldEdits across a background refresh of the same page.
    sealed class FieldEntry {
        public string Key;
        public TextBox Box;
        public Func<bool> Commit;
    }
    readonly List<FieldEntry> visibleFields = new List<FieldEntry>();
    int commitBatch;
    bool CommitAllFields() {
        bool ok=true;
        FieldEntry first=null;
        commitBatch++;
        try {
            foreach(FieldEntry entry in new List<FieldEntry>(visibleFields)) {
                if(!entry.Box.IsLoaded) { visibleFields.Remove(entry); continue; }
                if(!entry.Commit()) { ok=false; if(first==null) first=entry; }
            }
        } finally { commitBatch--; }
        if(first!=null) { first.Box.BringIntoView(); first.Box.Focus(); }
        return ok;
    }
    // Invalid state is keyed by the full field identity (rowId|action) and
    // pruned to fields that are actually present, so a stale entry can
    // never block Apply invisibly; a present invalid field shows its own
    // message and is focused when a commit is attempted.
    void PruneInvalid() {
        // The registry is rebuilt by Render before this runs, so its keys
        // are exactly the fields being shown (they may not be loaded yet).
        var live=new HashSet<string>();
        foreach(FieldEntry entry in visibleFields) live.Add(entry.Key);
        var stale=new List<string>();
        foreach(string key in invalid.Keys) if(!live.Contains(key)) stale.Add(key);
        foreach(string key in stale) invalid.Remove(key);
    }
    void ClearFieldEdits() { visibleFields.Clear(); fieldEdits.Clear(); invalid.Clear(); }
    ControlTemplate FieldTemplate(string key,string target,string body) {
        ControlTemplate result;
        if(!fieldTemplates.TryGetValue(key,out result)) {
            string head = "<ControlTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' xmlns:x='http://schemas.microsoft.com/winfx/2006/xaml' TargetType='"+target+"'>";
            result=(ControlTemplate)XamlReader.Parse(head+body+"</ControlTemplate>");
            fieldTemplates.Add(key,result);
        }
        return result;
    }

    static void FieldName(FrameworkElement c,string label,string action) {
        c.Tag=action;
        // AutomationId is assigned by Field/InputField, which know the
        // row instance; the bare action repeats across rows.
        AutomationProperties.SetName(c,label);
        c.ToolTip=label;
        ToolTipService.SetInitialShowDelay(c,500);
    }

    void StyleField(Control c,D spec,string entity="") {
        FieldName(c,EntityName(entity,S(spec,"label")),S(spec,"a"));
        c.Foreground=C("ink");
        c.Background=Finish("field");
        c.BorderBrush=C("controlEdge");
        c.BorderThickness=new Thickness(1);
        c.MinHeight=32;
        c.FontSize=14*scale;
        c.VerticalAlignment=VerticalAlignment.Center;
        c.SnapsToDevicePixels=true;
        c.FocusVisualStyle=null;
        foreach(string role in new[]{"focus","accent","onAccent","accentHover","accentDown","ink","muted","hover","selected","controlEdge","overlay","pressed"})
            c.Resources["rd."+role]=C(role);
        c.Resources["rd.handle"]=Finish("primary");
        c.Resources["rd.shell"]=SystemParameters.HighContrast?C("controlEdge"):Finish("rim");
        if(B(spec,"disabled")) { c.IsEnabled=false; c.Opacity=.6; }
    }

    CheckBox ToggleField(D spec,bool check,string entity="") {
        CheckBox b=new CheckBox();
        StyleField(b,spec,entity);
        b.IsChecked=B(spec,"value");
        b.Template=check ?
            FieldTemplate("check","CheckBox",@"
            <Grid Background='Transparent' Width='28'>
              <Border x:Name='Ring' Width='24' Height='24' CornerRadius='6' BorderThickness='2'/>
              <Border x:Name='Box' Width='16' Height='16' BorderThickness='1' BorderBrush='{TemplateBinding BorderBrush}' CornerRadius='4'>
                <Path x:Name='Tick' StrokeThickness='1.8' Stroke='{DynamicResource rd.onAccent}' Data='M1,6 L5,10 L12,2' Visibility='Collapsed' HorizontalAlignment='Center' VerticalAlignment='Center'/>
              </Border>
            </Grid>
            <ControlTemplate.Triggers>
              <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Box' Property='Background' Value='{DynamicResource rd.hover}'/></Trigger>
              <Trigger Property='IsChecked' Value='True'>
                <Setter TargetName='Box' Property='Background' Value='{DynamicResource rd.accent}'/>
                <Setter TargetName='Box' Property='BorderBrush' Value='{DynamicResource rd.accent}'/>
                <Setter TargetName='Tick' Property='Visibility' Value='Visible'/>
              </Trigger>
              <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Ring' Property='BorderBrush' Value='{DynamicResource rd.focus}'/></Trigger>
            </ControlTemplate.Triggers>") :
            FieldTemplate("switch","CheckBox",@"
            <Grid Background='Transparent' Width='48' FlowDirection='LeftToRight'>
              <Border x:Name='Ring' Width='48' Height='28' CornerRadius='14' BorderThickness='2'/>
              <Border x:Name='Track' Width='40' Height='20' BorderThickness='1' BorderBrush='{TemplateBinding BorderBrush}' CornerRadius='10'>
                <Ellipse x:Name='Knob' HorizontalAlignment='Left' Margin='3,0,0,0' Width='12' Height='12' Fill='{DynamicResource rd.muted}'>
                  <Ellipse.RenderTransform><TranslateTransform/></Ellipse.RenderTransform>
                </Ellipse>
              </Border>
            </Grid>
            <ControlTemplate.Triggers>
              <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Track' Property='Background' Value='{DynamicResource rd.hover}'/></Trigger>
              <Trigger Property='IsChecked' Value='True'>
                <Setter TargetName='Track' Property='Background' Value='{DynamicResource rd.handle}'/>
                <Setter TargetName='Track' Property='BorderBrush' Value='{DynamicResource rd.accent}'/>
                <Setter TargetName='Knob' Property='Fill' Value='{DynamicResource rd.onAccent}'/>
              </Trigger>
              <MultiTrigger><MultiTrigger.Conditions><Condition Property='IsChecked' Value='True'/><Condition Property='IsMouseOver' Value='True'/></MultiTrigger.Conditions>
                <Setter TargetName='Track' Property='Background' Value='{DynamicResource rd.accentHover}'/>
              </MultiTrigger>
              <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Ring' Property='BorderBrush' Value='{DynamicResource rd.focus}'/></Trigger>
            </ControlTemplate.Triggers>");
        Action<bool> draw=delegate(bool animate) {
            if(check) return;
            var knob=b.Template.FindName("Knob",b) as FrameworkElement;
            if(knob==null)return;
            var tr=new TranslateTransform(((TranslateTransform)knob.RenderTransform).X,0);
            knob.RenderTransform=tr;
            double target=b.IsChecked==true?20:0;
            if(animate && motion)
                tr.BeginAnimation(TranslateTransform.XProperty,new DoubleAnimation(target,TimeSpan.FromMilliseconds(120)) { EasingFunction=new QuadraticEase{EasingMode=EasingMode.EaseOut} });
            else tr.X=target;
        };
        b.Loaded+=delegate{draw(false);};
        Action changed=delegate{
            draw(true);
            // Locked while waiting: put the switch back instead of showing
            // a state that was never sent.
            if(!Send(S(spec,"a"),b.IsChecked==true?"true":"false")) { b.IsChecked=b.IsChecked!=true; draw(true); }
        };
        b.Click+=delegate{changed();};
        b.PreviewKeyDown+=delegate(object sender,KeyEventArgs e) {
            if(e.Key==Key.Enter){
                e.Handled=true;
                if(!e.IsRepeat) { b.IsChecked=b.IsChecked!=true; changed(); }
            }
        };
        return b;
    }

    ComboBox ChoiceField(D spec,string entity="") {
        var c=new ComboBox { MinWidth=110, MaxWidth=240, MaxDropDownHeight=330, IsTextSearchEnabled=true };
        StyleField(c,spec,entity);
        c.Template=FieldTemplate("choice","ComboBox",@"
          <Grid>
            <ToggleButton x:Name='Toggle' Focusable='False' ClickMode='Press' IsChecked='{Binding IsDropDownOpen,Mode=TwoWay,RelativeSource={RelativeSource TemplatedParent}}'
               Background='{TemplateBinding Background}' BorderBrush='{TemplateBinding BorderBrush}'>
              <ToggleButton.Template>
                <ControlTemplate TargetType='ToggleButton'>
                  <Border x:Name='Shell' CornerRadius='6' BorderThickness='1' Background='{TemplateBinding Background}' BorderBrush='{TemplateBinding BorderBrush}'/>
                  <ControlTemplate.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Shell' Property='Background' Value='{DynamicResource rd.hover}'/></Trigger></ControlTemplate.Triggers>
                </ControlTemplate>
              </ToggleButton.Template>
            </ToggleButton>
            <Border x:Name='Ring' CornerRadius='9' Margin='-4' BorderThickness='2' IsHitTestVisible='False'/>
            <Grid Margin='11,5' IsHitTestVisible='False'>
              <Grid.ColumnDefinitions><ColumnDefinition/><ColumnDefinition Width='20'/></Grid.ColumnDefinitions>
              <TextBlock Text='{TemplateBinding Text}' TextTrimming='CharacterEllipsis' VerticalAlignment='Center' Foreground='{TemplateBinding Foreground}'/>
              <Path Grid.Column='1' Data='M1,2 L5,6 L9,2' StrokeThickness='1.5' Stroke='{DynamicResource rd.muted}' VerticalAlignment='Center' HorizontalAlignment='Right'/>
            </Grid>
            <Popup x:Name='PART_Popup' Placement='Bottom' IsOpen='{TemplateBinding IsDropDownOpen}' AllowsTransparency='True' Focusable='False'>
              <Border MinWidth='{TemplateBinding ActualWidth}' MaxWidth='360' MaxHeight='{TemplateBinding MaxDropDownHeight}' Background='{DynamicResource rd.overlay}' BorderBrush='{DynamicResource rd.controlEdge}' BorderThickness='1' CornerRadius='8' Padding='4'>
                <ScrollViewer CanContentScroll='True' VerticalScrollBarVisibility='Auto'>
                  <ItemsPresenter KeyboardNavigation.DirectionalNavigation='Contained'/>
                </ScrollViewer>
              </Border>
            </Popup>
          </Grid>
          <ControlTemplate.Triggers>
            <Trigger Property='IsKeyboardFocusWithin' Value='True'><Setter TargetName='Ring' Property='BorderBrush' Value='{DynamicResource rd.focus}'/></Trigger>
          </ControlTemplate.Triggers>");
        var itemTemplate=FieldTemplate("option","ComboBoxItem",@"
            <Border x:Name='Item' Background='Transparent' CornerRadius='4' Padding='10,6' MinHeight='32'>
              <TextBlock Text='{TemplateBinding Content}' TextWrapping='Wrap' Foreground='{TemplateBinding Foreground}'/>
            </Border>
            <ControlTemplate.Triggers>
              <Trigger Property='IsSelected' Value='True'><Setter TargetName='Item' Property='Background' Value='{DynamicResource rd.selected}'/></Trigger>
              <Trigger Property='IsHighlighted' Value='True'><Setter TargetName='Item' Property='Background' Value='{DynamicResource rd.hover}'/></Trigger>
            </ControlTemplate.Triggers>");
        var style=new Style(typeof(ComboBoxItem));
        style.Setters.Add(new Setter(Control.TemplateProperty,itemTemplate));
        style.Setters.Add(new Setter(Control.ForegroundProperty,C("ink")));
        c.ItemContainerStyle=style;
        foreach(string text in Strings(spec,"options")) c.Items.Add(text);
        int selectedIndex=I(spec,"value",-1);
        c.SelectedIndex=selectedIndex>=0&&selectedIndex<c.Items.Count?selectedIndex:-1;
        int selected=c.SelectedIndex;
        Action submit=delegate{
            if(c.SelectedIndex<0||c.SelectedIndex==selected)return;
            int now=c.SelectedIndex;
            if(!Send(S(spec,"a"),now.ToString(CultureInfo.InvariantCulture))) { c.SelectedIndex=selected; return; }
            selected=now;
        };
        c.SelectionChanged+=delegate{ if(!c.IsDropDownOpen) submit(); };
        c.DropDownClosed+=delegate { submit(); };
        c.PreviewKeyDown+=delegate(object sender,KeyEventArgs e) {
            if(c.IsDropDownOpen && e.Key==Key.Escape) {
                c.SelectedIndex=selected;
                c.IsDropDownOpen=false;
                e.Handled=true;
            }
        };
        return c;
    }


    Slider SliderField(D spec,string entity=""){
        int low=I(spec,"min"),high=I(spec,"max",100);
        if(high<=low)high=low+1;
        var s=new Slider {
            Minimum=low,Maximum=high,Value=Clamp(I(spec,"value"),low,high),
            TickFrequency=1,IsSnapToTickEnabled=true,IsMoveToPointEnabled=true,
            SmallChange=1,LargeChange=high==100?10:5,
            FlowDirection=FlowDirection.LeftToRight,Width=220
        };
        StyleField(s,spec,entity);
        s.Template=FieldTemplate("range","Slider",@"
          <Grid Background='Transparent'>
            <Border x:Name='Ring' Margin='-4,0' Height='30' CornerRadius='8' BorderThickness='2'/>
            <Border Height='4' Background='{DynamicResource rd.controlEdge}' CornerRadius='2' Margin='6,0'/>
            <Track x:Name='PART_Track' Height='24' VerticalAlignment='Center'>
              <Track.DecreaseRepeatButton>
                <RepeatButton Command='{x:Static Slider.DecreaseLarge}' Focusable='False'>
                  <RepeatButton.Template><ControlTemplate TargetType='RepeatButton'>
                    <Grid Background='Transparent'><Border CornerRadius='2' Height='4' Margin='6,0,-9,0' Background='{DynamicResource rd.accent}'/></Grid>
                  </ControlTemplate></RepeatButton.Template>
                </RepeatButton>
              </Track.DecreaseRepeatButton>
              <Track.Thumb>
                <Thumb Width='18' Height='18' Focusable='False'>
                  <Thumb.Template><ControlTemplate TargetType='Thumb'>
                    <Grid>
                      <Ellipse x:Name='Handle' Fill='{DynamicResource rd.handle}' Stroke='{DynamicResource rd.shell}' StrokeThickness='1'/>
                      <Ellipse Fill='{DynamicResource rd.onAccent}' Margin='5'/>
                    </Grid>
                    <ControlTemplate.Triggers>
                      <Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Handle' Property='Fill' Value='{DynamicResource rd.accentHover}'/></Trigger>
                      <Trigger Property='IsDragging' Value='True'><Setter TargetName='Handle' Property='Fill' Value='{DynamicResource rd.accentDown}'/></Trigger>
                    </ControlTemplate.Triggers>
                  </ControlTemplate></Thumb.Template>
                </Thumb>
              </Track.Thumb>
              <Track.IncreaseRepeatButton>
                <RepeatButton Command='{x:Static Slider.IncreaseLarge}' Focusable='False'>
                  <RepeatButton.Template><ControlTemplate TargetType='RepeatButton'><Border Background='Transparent'/></ControlTemplate></RepeatButton.Template>
                </RepeatButton>
              </Track.IncreaseRepeatButton>
            </Track>
          </Grid>
          <ControlTemplate.Triggers>
            <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Ring' Property='BorderBrush' Value='{DynamicResource rd.focus}'/></Trigger>
          </ControlTemplate.Triggers>");
        s.PreviewKeyDown+=delegate(object sender,KeyEventArgs e) {
            double step=(Keyboard.Modifiers & ModifierKeys.Shift)!=0?s.LargeChange:1;
            double n=s.Value;
            switch(e.Key) {
                case Key.Left: case Key.Down: n-=step;break;
                case Key.Right:case Key.Up:n+=step;break;
                case Key.PageUp:n+=s.LargeChange;break;
                case Key.PageDown:n-=s.LargeChange;break;
                case Key.End:n=s.Maximum;break;
                case Key.Home:n=s.Minimum;break;
                default:return;
            }
            e.Handled=true;
            s.Value=Math.Max(s.Minimum,Math.Min(s.Maximum,n));
        };
        return s;
    }

    string FieldDigits(string value) {
        if(!fa)return value;
        char[] chars=value.ToCharArray();
        for(int i=0;i<chars.Length;i++) if(chars[i]>='0'&&chars[i]<='9') chars[i]=(char)('۰'+(chars[i]-'0'));
        return new string(chars);
    }
    static string ReadFieldDigits(string value) {
        char[] chars=value.Trim().ToCharArray();
        for(int i=0;i<chars.Length;i++) {
            if(chars[i]>='۰'&&chars[i]<='۹') chars[i]=(char)('0'+(chars[i]-'۰'));
            else if(chars[i]>='٠'&&chars[i]<='٩') chars[i]=(char)('0'+(chars[i]-'٠'));
        }
        return new string(chars);
    }
    FrameworkElement InputField(D spec,string rowId,bool numeric,Slider slider,bool test,string entity=""){
        string action=S(spec,"a");
        string key=rowId+"|"+action;
        string original=S(spec,"value");
        string display=numeric?FieldDigits(original):original;
        string pending;
        var box=new TextBox{
            Text=fieldEdits.TryGetValue(key,out pending)?pending:display,
            Padding=new Thickness(9,4,9,4), MinWidth=numeric?52:126,
            Width=numeric?Math.Max(52,Math.Min(120,(display.Length+2)*10*scale)):186,
            VerticalContentAlignment=VerticalAlignment.Center,MaxLength=numeric?11:2048,
            HorizontalContentAlignment=numeric?HorizontalAlignment.Center:HorizontalAlignment.Left,
            TextAlignment=numeric?TextAlignment.Center:TextAlignment.Left
        };
        StyleField(box,spec,entity);
        SetAutomationId(box,rowId+"|"+action+"|text");
        if(slider!=null)SetAutomationId(slider,rowId+"|"+action+"|range");
        // The text box and its slider are separate focus targets sharing
        // one action; register each under its own instance key so focus
        // returns to the one that had it, not to the wrapper's first child.
        RegisterFocus(box,rowId+"|"+action+"|text");
        if(slider!=null) RegisterFocus(slider,rowId+"|"+action+"|range");
        if(numeric){
            System.Windows.Documents.Typography.SetNumeralAlignment(box,FontNumeralAlignment.Tabular);
            box.FlowDirection=FlowDirection.LeftToRight;
            box.TextAlignment=TextAlignment.Center;
        }
        box.CaretBrush=C("ink");
        box.SelectionBrush=C("accent");
        box.SelectionOpacity=.42;
        box.Template=FieldTemplate("input","TextBox",@"
          <Grid>
            <Border x:Name='Ring' BorderThickness='2' Margin='-4' CornerRadius='9'/>
            <Border x:Name='Shell' CornerRadius='6' Background='{TemplateBinding Background}' BorderBrush='{TemplateBinding BorderBrush}' BorderThickness='{TemplateBinding BorderThickness}'>
              <ScrollViewer x:Name='PART_ContentHost' VerticalAlignment='Center' HorizontalScrollBarVisibility='Hidden' VerticalScrollBarVisibility='Hidden'/>
            </Border>
          </Grid>
          <ControlTemplate.Triggers>
            <Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Ring' Property='BorderBrush' Value='{DynamicResource rd.focus}'/></Trigger>
          </ControlTemplate.Triggers>");
        string unit=S(spec,"unit");
        int min=I(spec,"min"),max=I(spec,"max",100);
        if(max<min)max=min;
        var wrapper=new StackPanel();
        var line=new WrapPanel{VerticalAlignment=VerticalAlignment.Center,FlowDirection=numeric?FlowDirection.LeftToRight:FlowDirection};
        if(slider!=null){
            slider.Margin=new Thickness(0,0,14,0);
            line.Children.Add(slider);
        }
        line.Children.Add(box);
        if(unit.Length>0){
            var suffix=Txt(unit,13,"muted");
            suffix.Margin=new Thickness(5,0,0,0);
            suffix.VerticalAlignment=VerticalAlignment.Center;
            line.Children.Add(suffix);
        }
        wrapper.Children.Add(line);
        var message=Txt("",12,"error");
        AutomationProperties.SetLiveSetting(message,AutomationLiveSetting.Polite);
        message.Visibility=Visibility.Collapsed;
        message.TextWrapping=TextWrapping.Wrap;
        message.MaxWidth=slider==null?140:240;
        message.Margin=new Thickness(0,5,0,0);
        wrapper.Children.Add(message);
        bool composing=false,fromSlider=false;
        Func<bool> validate=delegate{
            if(!numeric)return true;
            int n;
            string proposed=ReadFieldDigits(box.Text);
            bool good=proposed==original || (int.TryParse(proposed,NumberStyles.None,CultureInfo.InvariantCulture,out n) && n>=min && n<=max);
            string reason=good?"":String.Format(T("Enter {0} to {1}.","عددی از {0} تا {1} وارد کنید."),FieldDigits(min.ToString()),FieldDigits(max.ToString()));
            bool changed=invalid.ContainsKey(key)==good;
            if(good)invalid.Remove(key);
            else invalid[key]=reason;
            box.BorderBrush=C(good?"controlEdge":"error");
            message.Text=reason;
            message.Visibility=good?Visibility.Collapsed:Visibility.Visible;
            AutomationProperties.SetHelpText(box,reason);
            if(changed)ValidationChanged();
            return good;
        };
        Func<bool> commit=delegate{
            if(test)return true;
            if(composing||!validate())return false;
            string proposed=numeric?ReadFieldDigits(box.Text):box.Text;
            if(proposed!=original) {
                // Locked while waiting (or applying): keep the edit instead
                // of dropping it; a later Save/Review/Apply commits it.
                if(!Send(action,proposed)) { fieldEdits[key]=box.Text; return false; }
                original=proposed;
                if(slider!=null){
                    int parsed;
                    if(Int32.TryParse(proposed,NumberStyles.Integer,CultureInfo.InvariantCulture,out parsed)){
                        fromSlider=true;slider.Value=Math.Max(slider.Minimum,Math.Min(slider.Maximum,parsed));fromSlider=false;
                    }
                }
            }
            fieldEdits.Remove(key);
            return true;
        };
        if(!test)visibleFields.Add(new FieldEntry{Key=key,Box=box,Commit=commit});
        box.LostKeyboardFocus+=delegate{
            composing=false;
            if(!box.IsLoaded)return;
            if(overlay!=null){
                // A dialog opening over the page must not commit the field
                // behind it; a field inside the dialog still commits.
                bool inOverlay=false;
                for(DependencyObject p=box;p!=null;p=VisualTreeHelper.GetParent(p))
                    if(p==overlay){inOverlay=true;break;}
                if(!inOverlay)return;
            }
            // Focus moving to Save/Review/Apply: that action commits every
            // visible field itself. Committing here first would set waiting
            // and lock the very button being clicked.
            var focused=Keyboard.FocusedElement as FrameworkElement;
            string focusedAction=focused==null?null:focused.Tag as string;
            if(focusedAction!=null&&NeedsFieldCommit(focusedAction))return;
            commit();
        };
        TextCompositionManager.AddPreviewTextInputStartHandler(box,delegate{composing=true;});
        TextCompositionManager.AddPreviewTextInputHandler(box,delegate{composing=false;});
        box.TextChanged+=delegate{
            if(test||fromSlider)return;
            fieldEdits[key]=box.Text;
            validate();
        };
        box.PreviewKeyDown+=delegate(object sender,KeyEventArgs e){
            if(composing||e.Key==Key.ImeProcessed||e.Key==Key.DeadCharProcessed)return;
            if(e.Key==Key.Escape && fieldEdits.ContainsKey(key)){
                box.Text=numeric?FieldDigits(original):original;
                fieldEdits.Remove(key);
                box.SelectAll();
                e.Handled=true;
            }else if(!test && e.Key==Key.Enter && Keyboard.Modifiers==ModifierKeys.None){
                e.Handled=true;
                commit();
            }
        };
        if(slider!=null){
            int sent=(int)slider.Value;
            bool dragging=false;
            Action submit=delegate{
                int now=(int)Math.Round(slider.Value);
                if(now==sent)return;
                string value=now.ToString(CultureInfo.InvariantCulture);
                if(!Send(action,value)) { fieldEdits[key]=box.Text; return; }
                sent=now;
                original=value;
            };
            slider.PreviewMouseLeftButtonDown+=delegate{dragging=true;};
            slider.AddHandler(Mouse.PreviewMouseUpEvent,new MouseButtonEventHandler(delegate(object o,MouseButtonEventArgs e){
                if(e.ChangedButton==MouseButton.Left && dragging){dragging=false;submit();}
            }),true);
            slider.LostMouseCapture+=delegate{if(dragging){dragging=false;submit();}};
            slider.ValueChanged+=delegate{
                if(fromSlider){sent=(int)slider.Value;return;}
                fromSlider=true;
                box.Text=FieldDigits(((int)Math.Round(slider.Value)).ToString(CultureInfo.InvariantCulture));
                fieldEdits.Remove(key);
                validate();
                fromSlider=false;
                if(!dragging)submit();
            };
        }
        if(pending!=null)validate();
        return wrapper;
    }

    FrameworkElement Field(D spec,string rowId,string entity="") {
        if(spec==null)spec=new D();
        FrameworkElement result;
        switch(S(spec,"type")){
            case "slider": result=InputField(spec,rowId,true,SliderField(spec,entity),false,entity);break;
            case "number": result=InputField(spec,rowId,true,null,false,entity);break;
            case "input": result=InputField(spec,rowId,false,null,false,entity);break;
            case "test": result=InputField(spec,rowId,false,null,true,entity);break;
            case "choice": result=ChoiceField(spec,entity);RegisterFocus(result,rowId+"|"+S(spec,"a"));SetAutomationId(result,rowId+"|"+S(spec,"a"));break;
            case "switch": result=ToggleField(spec,false,entity);RegisterFocus(result,rowId+"|"+S(spec,"a"));SetAutomationId(result,rowId+"|"+S(spec,"a"));break;
            case "check": result=ToggleField(spec,true,entity);RegisterFocus(result,rowId+"|"+S(spec,"a"));SetAutomationId(result,rowId+"|"+S(spec,"a"));break;
            default:result=ButtonFor(spec,rowId,entity);break;
        }
        RegisterMutating(result,S(spec,"a"));
        return result;
    }
}
}
