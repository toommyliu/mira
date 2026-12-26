package mira.game {
  public class Names {
    internal static const NON_ASCII:RegExp = /[^\x00-\x7f]/;
    private static const PADDING:RegExp = /^\s+|\s+$/g;

    public static function matches(stored:Object, wanted:String):Boolean {
      var name:String = String(stored || "").toLowerCase();
      return name == wanted || name.indexOf(wanted) >= 0 && name.replace(PADDING, "") == wanted;
    }
  }
}
