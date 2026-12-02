package mira.ui {
  import flash.display.DisplayObject;
  import flash.display.Stage;
  import flash.events.MouseEvent;

  import mira.Main;

  public class QuestTrackerWheel {
    // QTrackerMC lays txtDetail out from this y and scrolls it by moving it up from there.
    private static const TEXT_TOP:Number = 22;

    public static function init(stage:Stage):void {
      stage.addEventListener(MouseEvent.MOUSE_WHEEL, onWheel);
    }

    private static function onWheel(event:MouseEvent):void {
      var tracker:* = Main.resolvePath(Main.Game, ["ui", "mcQTracker"], true);
      if (tracker == null || !tracker.contains(event.target as DisplayObject)) {
        return;
      }

      var text:* = tracker.txtDetail;
      var bar:* = tracker.scr;
      if (text.height <= bar.height) {
        return;
      }

      var max:Number = text.height - bar.b.height;
      var line:Number = text.getLineMetrics(0).height;
      var position:Number = Math.min(max, Math.max(0, TEXT_TOP - text.y - event.delta * line));
      text.y = TEXT_TOP - position;
      bar.h.y = position / max * (bar.b.height - bar.h.height);
    }
  }
}
