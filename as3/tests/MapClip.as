package {
  import flash.display.MovieClip;
  public dynamic class MapClip extends MovieClip {
    public var label:String = "Enter";
    override public function get currentLabel():String { return label; }
    override public function get isPlaying():Boolean { return false; }
  }
}
