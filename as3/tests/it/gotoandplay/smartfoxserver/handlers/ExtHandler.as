package it.gotoandplay.smartfoxserver.handlers {
  public class ExtHandler {
    private var connection:Object;
    public function ExtHandler(sfc:Object) { connection = sfc; }
    public function handleMessage(body:*, type:String):void {
      connection.record(type, type == "xml" ? body.toXMLString() : body);
    }
  }
}
