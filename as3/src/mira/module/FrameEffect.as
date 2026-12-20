package mira.module {
  import flash.events.Event;
  import mira.Main;

  public class FrameEffect {
    private var active:Boolean;
    private var visible:Boolean = true;

    public function get enabled():Boolean {
      return active;
    }

    public function set enabled(value:Boolean):void {
      if (value == active) {
        return;
      }
      active = value;
      sync();
    }

    public function set presenting(value:Boolean):void {
      if (value == visible) {
        return;
      }
      visible = value;
      if (active) {
        sync();
      }
    }

    protected function get running():Boolean {
      return active && visible;
    }

    protected function get needsFrames():Boolean {
      return running;
    }

    private function sync():void {
      if (needsFrames) {
        Main.getInstance().getStage().addEventListener(Event.ENTER_FRAME, update);
      } else {
        Main.getInstance().getStage().removeEventListener(Event.ENTER_FRAME, update);
      }
      onToggle(Main.Game);
    }

    private function update(event:Event):void {
      onFrame(Main.Game);
    }

    protected function onToggle(game:*):void {}
    protected function onFrame(game:*):void {}
  }
}
