package mira.game {
  import mira.Main;

  [BridgeNamespace("packets")]
  public class Packets {
    [BridgeExport]
    public static function sendToServer(packet:String):void {
      Main.Game.sfc.sendString(packet);
    }

    [BridgeExport]
    public static function sendToClient(packet:String, type:String):void {
      Main.sendClientPacket(packet, type);
    }

    [BridgeExport]
    public static function setServerLines(enabled:Boolean):void {
      Main.setServerPacketLines(enabled);
    }
  }
}
