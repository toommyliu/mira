package {
  import flash.events.EventDispatcher;

  public class LPFFrameBankAQ extends EventDispatcher {
    public static var reads:int;
    private static var current:LPFFrameBankAQ;
    public var layout:Object = {events: {}};
    public var refreshes:int;

    public function LPFFrameBankAQ() { current = this; }

    public static function get active():Object {
      reads++;
      return current;
    }

    public function getLayout():Object { return layout; }

    public function notify(event:Object):void {
      if (event.eventType == "refreshInventory") refreshes++;
    }
  }
}
