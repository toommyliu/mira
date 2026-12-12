package mira.module {
  import flash.events.Event;
  import mira.Main;

  public class FrameEffect {
    private var active:Boolean;

    public function get enabled():Boolean {
      return active;
    }

    public function set enabled(value:Boolean):void {
      if (value == active) {
        return;
      }
      active = value;
      if (active) {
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
