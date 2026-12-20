package {
  public class LPFFrameBankAQ {
    public static var reads:int;

    public static function get active():Object {
      reads++;
      return null;
    }
  }
}
